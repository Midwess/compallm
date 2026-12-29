use super::assembly::decode;
use super::entities::{price_book, rate};
use compallm_core::catalog::{Meter, MeteredRate, Price, Quantity, Rate, Unknown};
use sea_orm::{
    ActiveEnum, ColumnTrait, ConnectionTrait, DbErr, EntityTrait, ExprTrait, JoinType, QueryFilter,
    QuerySelect,
};
use std::collections::BTreeMap;

pub async fn load_facing_price(
    db: &impl ConnectionTrait,
    organization_id: i64,
    book_id: i64,
) -> Result<Option<Price>, DbErr> {
    let rows = rate::Entity::find()
        .join(
            JoinType::InnerJoin,
            rate::Entity::belongs_to(price_book::Entity)
                .from(rate::Column::PriceBookId)
                .to(price_book::Column::Id)
                .into(),
        )
        .filter(rate::Column::PriceBookId.eq(book_id))
        .filter(price_book::Column::ExplicitUnknown.eq(false))
        .filter(price_book::Column::UserId.is_null())
        .filter(
            price_book::Column::OrganizationId
                .is_null()
                .or(price_book::Column::OrganizationId.eq(organization_id)),
        )
        .all(db)
        .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    let mut rates = BTreeMap::new();
    for row in rows {
        let (meter, price) = <(Meter, Rate)>::try_from(row)?;
        if rates.insert(meter, price).is_some() {
            return Ok(Some(Price::Unknown(Unknown::Unknown)));
        }
    }
    Ok(Some(Price::Rates(rates)))
}

impl TryFrom<rate::Model> for (Meter, Rate) {
    type Error = DbErr;

    fn try_from(row: rate::Model) -> Result<Self, DbErr> {
        let meter = decode(row.meter.to_value().into())?;
        let invalid = |_: &str| DbErr::Custom("invalid stored facing-model rate".into());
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
