use super::assembly::decode;
use super::entities::{BillingUnit, CurrencyCode, UsageMeter, model, price_book, rate, rule};
use compallm_core::catalog::{
    Meter, MeteredRate, Price, PromptBand, Quantity, Rate, TokenPrice, TokenPriceSchedule, Unknown,
};
use sea_orm::{
    ActiveEnum, ColumnTrait, DbErr, EntityTrait, ExprTrait, FromQueryResult, JoinType, QueryFilter,
    QueryResult, QuerySelect, QueryTrait, Select,
    prelude::BigDecimal,
    sea_query::{
        Asterisk, CommonTableExpression, DynIden, Expr, IntoIden, Order, Query, SelectStatement,
        UnionType, WithClause, WithQuery,
    },
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

const ONE_HOUR_CACHE: &str = "request.cache_ttl_seconds == 3600";
const TWELVE_HOUR_CACHE: &str = "request.cache_ttl_seconds == 43200";
const INPUT_ABOVE: &str = "usage.input_tokens > ";
const INPUT_FROM: &str = "usage.input_tokens >= ";
const INPUT_UP_TO: &str = "usage.input_tokens <= ";

/// Adds the price books of the selected routes to the query that selects them.
///
/// The route query needs the columns `organization_id`, `price_book_id`, and
/// `provider_price_book_id`, and no column named like one of [`RateRow`]. The result has one row
/// for each route, then one row for each rate. A rate row has null route columns, and a route row
/// has a null `book_id`. Each organization gets the rates of a price book once, however many of
/// its routes use the book. Read them with [`PriceBooks`].
pub fn with_prices(routes: SelectStatement) -> WithQuery {
    let [route_table, books, rates] =
        ["selected_routes", "selected_books", "selected_rates"].map(IntoIden::into_iden);
    let book = |column: &'static str| {
        Query::select()
            .expr_as(
                Expr::col((route_table.clone(), "organization_id")),
                "book_organization_id",
            )
            .expr_as(Expr::col((route_table.clone(), column)), "book_id")
            .from(route_table.clone())
            .take()
    };
    let selected_books = book("price_book_id")
        .union(UnionType::Distinct, book("provider_price_book_id"))
        .take();

    let base = rate_columns(
        known_rates(),
        &books,
        rate::Column::PriceBookId.into_expr(),
        Expr::val(None::<String>),
        Expr::val(None::<i32>),
        Expr::val(None::<i64>),
    );
    let overrides = rate_columns(
        known_rates()
            .join(
                JoinType::InnerJoin,
                rate::Entity::belongs_to(rule::Entity)
                    .from(rate::Column::PriceBookId)
                    .to(rule::Column::ThenPriceBookId)
                    .into(),
            )
            .join(
                JoinType::InnerJoin,
                rule::Entity::belongs_to(model::Entity)
                    .from(rule::Column::CatalogModelId)
                    .to(model::Column::Id)
                    .into(),
            )
            .filter(
                rule::Column::WhenCel
                    .is_in([ONE_HOUR_CACHE, TWELVE_HOUR_CACHE])
                    .or(rule::Column::WhenCel.starts_with(INPUT_ABOVE))
                    .or(rule::Column::WhenCel.starts_with(INPUT_FROM)),
            ),
        &books,
        model::Column::PriceBookId.into_expr(),
        rule::Column::WhenCel.into_expr(),
        rule::Column::Priority.into_expr(),
        rule::Column::Id.into_expr(),
    );

    let result = Query::select()
        .column((route_table.clone(), Asterisk))
        .column((rates.clone(), Asterisk))
        .from(route_table.clone())
        // PostgreSQL accepts a full join without a key only if its condition is a constant, so
        // this cannot be a bound value.
        .join(
            JoinType::FullOuterJoin,
            rates.clone(),
            Expr::Constant(false.into()),
        )
        // A rule with a higher priority replaces earlier rates.
        .order_by((rates.clone(), "priority"), Order::Asc)
        .order_by((rates.clone(), "rule_id"), Order::Asc)
        .take();
    let table = |name: DynIden, query: SelectStatement| {
        CommonTableExpression::new()
            .table_name(name)
            .query(query)
            .to_owned()
    };
    WithClause::new()
        .cte(table(route_table, routes))
        .cte(table(books, selected_books))
        .cte(table(
            rates,
            base.clone().union(UnionType::All, overrides).take(),
        ))
        .to_owned()
        .query(result)
}

/// Selects the columns of [`RateRow`] for the selected books that `book_id` names.
fn rate_columns(
    rates: Select<rate::Entity>,
    books: &DynIden,
    book_id: Expr,
    when_cel: Expr,
    priority: Expr,
    rule_id: Expr,
) -> SelectStatement {
    let organization = Expr::col((books.clone(), "book_organization_id"));
    let visible =
        price_book::Column::OrganizationId
            .is_null()
            .or(price_book::Column::OrganizationId
                .into_expr()
                .eq(organization.clone()));
    rates
        .select_only()
        .expr_as(organization, "book_organization_id")
        .expr_as(Expr::col((books.clone(), "book_id")), "book_id")
        .expr_as(when_cel, "when_cel")
        .expr_as(priority, "priority")
        .expr_as(rule_id, "rule_id")
        .columns([
            rate::Column::Meter,
            rate::Column::Amount,
            rate::Column::PerQuantity,
            rate::Column::Unit,
            rate::Column::Currency,
            rate::Column::Estimate,
        ])
        .into_query()
        .join(
            JoinType::InnerJoin,
            books.clone(),
            book_id
                .eq(Expr::col((books.clone(), "book_id")))
                .and(visible),
        )
        .take()
}

/// The prices of a route. A price is absent if its book has no usable rates.
#[derive(Clone, Default)]
pub struct RoutePrices {
    pub facing: Option<Arc<TokenPriceSchedule>>,
    pub provider: Option<Arc<TokenPriceSchedule>>,
}

/// The price books in the rows of [`with_prices`], by organization and book.
pub struct PriceBooks(HashMap<(i64, i64), Result<Arc<TokenPriceSchedule>, DbErr>>);

impl PriceBooks {
    /// Fails if a stored rate of either book is invalid. Other books are not affected.
    pub fn route_prices(
        &self,
        organization_id: i64,
        facing: Option<i64>,
        provider: Option<i64>,
    ) -> Result<RoutePrices, &DbErr> {
        let price = |book: Option<i64>| {
            book.and_then(|book| self.0.get(&(organization_id, book)))
                .map(|price| price.as_ref().map(Arc::clone))
                .transpose()
        };
        Ok(RoutePrices {
            facing: price(facing)?,
            provider: price(provider)?,
        })
    }
}

impl TryFrom<&[QueryResult]> for PriceBooks {
    type Error = DbErr;

    fn try_from(rows: &[QueryResult]) -> Result<Self, DbErr> {
        let mut books = HashMap::new();
        for row in rows {
            let Some(book) = row.try_get::<Option<i64>>("", "book_id")? else {
                continue;
            };
            let organization = row.try_get::<i64>("", "book_organization_id")?;
            let price = books
                .entry((organization, book))
                .or_insert_with(|| Ok(StoredPrice::default()));
            if let Ok(stored) = price
                && let Err(error) =
                    RateRow::from_query_result(row, "").and_then(|rate| stored.add(rate))
            {
                *price = Err(error);
            }
        }
        Ok(Self(
            books
                .into_iter()
                .filter_map(|(key, stored)| {
                    let price = stored.map(Option::<TokenPriceSchedule>::from).transpose()?;
                    Some((key, price.map(Arc::new)))
                })
                .collect(),
        ))
    }
}

#[derive(FromQueryResult)]
struct RateRow {
    /// Absent for a base rate.
    when_cel: Option<String>,
    meter: UsageMeter,
    amount: Option<BigDecimal>,
    per_quantity: Option<BigDecimal>,
    unit: BillingUnit,
    currency: Option<CurrencyCode>,
    estimate: bool,
}

#[derive(Default)]
struct StoredPrice {
    base: BTreeMap<Meter, Rate>,
    cache_write_1h: Option<Rate>,
    cache_write_12h: Option<Rate>,
    bands: Vec<PromptBand>,
}

impl StoredPrice {
    fn add(&mut self, row: RateRow) -> Result<(), DbErr> {
        let condition = match row.when_cel.as_deref().map(RateCondition::parse) {
            None => RateCondition::default(),
            Some(Some(condition)) => condition,
            Some(None) => return Ok(()),
        };
        let (meter, rate) = <(Meter, Rate)>::try_from(row)?;
        if condition.lifetime.is_some() && meter != Meter::CacheWriteTokens {
            return Ok(());
        }
        let Some(min_input_tokens) = condition.min_input_tokens else {
            match condition.lifetime {
                None => {
                    self.base.insert(meter, rate);
                }
                Some(CacheLifetime::OneHour) => self.cache_write_1h = Some(rate),
                Some(CacheLifetime::TwelveHours) => self.cache_write_12h = Some(rate),
            }
            return Ok(());
        };
        let mut price = TokenPrice {
            base: Price::Unknown(Unknown::Unknown),
            cache_write_1h: None,
            cache_write_12h: None,
        };
        match condition.lifetime {
            None => price.base = Price::Rates(BTreeMap::from([(meter, rate)])),
            Some(CacheLifetime::OneHour) => price.cache_write_1h = Some(rate),
            Some(CacheLifetime::TwelveHours) => price.cache_write_12h = Some(rate),
        }
        self.bands.push(PromptBand {
            min_input_tokens,
            max_input_tokens: condition.max_input_tokens,
            price,
        });
        Ok(())
    }
}

impl From<StoredPrice> for Option<TokenPriceSchedule> {
    fn from(stored: StoredPrice) -> Self {
        let StoredPrice {
            base,
            cache_write_1h,
            cache_write_12h,
            bands,
        } = stored;
        if base.is_empty()
            && cache_write_1h.is_none()
            && cache_write_12h.is_none()
            && bands.is_empty()
        {
            return None;
        }
        let base = if base.is_empty() {
            Price::Unknown(Unknown::Unknown)
        } else {
            Price::Rates(base)
        };
        Some(TokenPriceSchedule::new(
            TokenPrice {
                base,
                cache_write_1h,
                cache_write_12h,
            },
            bands,
        ))
    }
}

#[derive(Clone, Copy)]
enum CacheLifetime {
    OneHour,
    TwelveHours,
}

/// When a catalog rule changes token rates. Both input limits are inclusive.
#[derive(Default)]
struct RateCondition {
    min_input_tokens: Option<u64>,
    max_input_tokens: Option<u64>,
    lifetime: Option<CacheLifetime>,
}

impl RateCondition {
    /// Returns `None` if any part of the condition is not a prompt size or a cache lifetime.
    fn parse(when: &str) -> Option<Self> {
        let mut condition = Self::default();
        for term in when.split(" && ") {
            if term == ONE_HOUR_CACHE {
                condition.lifetime = Some(CacheLifetime::OneHour);
            } else if term == TWELVE_HOUR_CACHE {
                condition.lifetime = Some(CacheLifetime::TwelveHours);
            } else if let Some(tokens) = term.strip_prefix(INPUT_ABOVE) {
                condition.min_input_tokens = Some(tokens.parse::<u64>().ok()?.checked_add(1)?);
            } else if let Some(tokens) = term.strip_prefix(INPUT_FROM) {
                condition.min_input_tokens = Some(tokens.parse().ok()?);
            } else {
                let tokens = term.strip_prefix(INPUT_UP_TO)?;
                condition.max_input_tokens = Some(tokens.parse().ok()?);
            }
        }
        Some(condition)
    }
}

/// Selects the rates of known prices that do not belong to one user.
fn known_rates() -> Select<rate::Entity> {
    rate::Entity::find()
        .join(
            JoinType::InnerJoin,
            rate::Entity::belongs_to(price_book::Entity)
                .from(rate::Column::PriceBookId)
                .to(price_book::Column::Id)
                .into(),
        )
        .filter(price_book::Column::ExplicitUnknown.eq(false))
        .filter(price_book::Column::UserId.is_null())
}

impl TryFrom<RateRow> for (Meter, Rate) {
    type Error = DbErr;

    fn try_from(row: RateRow) -> Result<Self, DbErr> {
        let meter = decode(row.meter.to_value().into())?;
        let invalid = |_: &str| DbErr::Custom("invalid stored model rate".into());
        let rate = match (row.amount, row.per_quantity, row.currency) {
            (Some(amount), Some(quantity), Some(currency)) => Rate::Metered(MeteredRate {
                amount: amount
                    .normalized()
                    .to_plain_string()
                    .parse()
                    .map_err(invalid)?,
                per: Quantity {
                    quantity: quantity
                        .normalized()
                        .to_plain_string()
                        .parse()
                        .map_err(invalid)?,
                    unit: decode(row.unit.to_value().into())?,
                },
                currency: decode(currency.to_value().into())?,
                estimate: row.estimate,
                source: None,
                note: None,
            }),
            _ => Rate::Unknown(Unknown::Unknown),
        };
        Ok((meter, rate))
    }
}
