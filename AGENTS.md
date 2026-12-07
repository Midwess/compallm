The YAML below is the project’s agent configuration panel: treat its settings as feature toggles and its flows and conventions as instructions to follow.
Check it for every request, detect the user’s intent, follow all applicable flows, and read the linked files. `must`, `never`, `when`, and `except` express requirements, prohibitions, conditions,
and exceptions; `steps` are ordered. Paths are repository-relative. Explicit user instructions take precedence.

```yaml
policy:
  doc-first: false # Implementation need not wait for documentation.
  backward-compatibility: false # Preserve only when explicitly requested.
  issue-required-to-start: false
  preserve: unrelated working-tree changes
  restricted_changes:
    - DbContext
    - PostgresConnection
    - ConnectionTrait
  restricted_changes_rule: |
    Database context and connection lifecycle code is critical infrastructure. This restriction covers the listed types and related connection traits, scope handling, transactions, pooling, and RLS context setup. Follow the existing implementation and avoid changing or extending it as part of routine feature work or refactoring. If a change is necessary, explain the specific reason and proposed scope, then ask for explicit user permission before editing. Task authorization alone does not authorize changes to this infrastructure unless the user explicitly includes them.
  context_scope_attributes: |
    Prefer #[db_context::root] or #[db_context::current] on async functions that need a function-wide database scope instead of nesting the body in scope(async { ... }). Import compallm_core::persistent::db_context (crate::persistent::db_context inside Core). root enters an explicit root context; current preserves the caller's authority and transaction. Both provide an implicit local db binding for the selected context, restore the previous scope, and require a Result return type whose error accepts ConnectionError. Use db inside the function, including transaction!(db, { ... }), instead of DbContext::current(); reserve the name db for the generated binding. Attributes do not start transactions, authenticate, authorize, or replace required domain checks. DbContext centrally reuses same-authority nested transactions and rejects cross-authority scope/transaction switches before effects; do not repeat these checks in services. Ordinary repositories inherit the active context without an extra attribute. These macros do not waive restricted_changes: changes to context infrastructure still require explicit user permission.

  migrations: respect user restrictions; startup and database tests may apply migrations
  before-planning-or-changes: read root README and relevant Wiki architecture and focused pages in full from a freshly fetched external checkout; discover filenames via Home.md and _Sidebar.md; report access failures without inventing rules or using stale content

flows:
  discuss-research:
    steps: inspect → research → explain
    never: implement discussed changes unless requested; keep unresolved business rules explicit
  coding-implement-refactoring:
    steps: inspect → code → verify
    conventions: apply engineering conventions below
    during-code:
      unit-test: false
    after-code:
      unit-test: false
    testing:
      scope: core business logic; important main flows and critical edge cases
      unit-tests-per-function: 0–2
      location: tests/ directories only; shared Rust tests in test/tests/; consumer business logic in the consuming application’s tests/
      never: tests under api/ or inline in application source; tests of framework or dependency behavior, strings, logs, print content, error messages, or input validation
      storybook: no unit tests, automated browser or interaction suites, test runners, or libs/storybook/tests; validate with lint, type checks, builds, and manual inspection
    when-behavior-or-architecture-changes: update relevant Wiki documentation and ADR as needed; implementation need not wait for publication
    when-writing-code-comments: use .agents/skills/writing/SKILL.md
  write-review:
    applies-to: code comments, documentation, Wiki, technical prose
    steps: inspect → write → review
    skill: .agents/skills/writing/SKILL.md
    never: implement discussed changes unless requested
    product-docs: Compallm Wiki at https://github.com/Midwess/compallm.wiki.git; never recreate a local docs tree or documentation website
    organization: feature architecture pages own decisions and open questions; focused feature pages own flows and configuration; maintain Home.md and _Sidebar.md when adding or renaming pages
    content: current architecture and direct solution; keep responsibilities, data flow, contracts, constraints, operational guidance, implementation status, and unresolved requirements as relevant
    exclude: visual design, superseded alternatives, dates, review history, implementation diaries, and PR or branch narratives
    adr: under six minutes including diagrams and tables; estimate 200 words per minute plus at least 30 seconds per diagram; aim for 500–800 words or fewer
  create-issue:
    steps: clarify → write → create
    skill: .agents/skills/create-issue/SKILL.md
    when-bug: .agents/skills/create-bug/SKILL.md
    when-feature: .agents/skills/create-feature/SKILL.md
    when-task: .agents/skills/create-task/SKILL.md
  find-link-issue:
    steps: inspect → reuse or link
    skills:
      - .agents/skills/related-issues/SKILL.md
      - .agents/skills/link-issue/SKILL.md
  create-pr:
    steps: review → unit-test -> run linter -> find issue → link → create
    before-creation:
      - use .agents/skills/related-issues/SKILL.md to inspect current PR, branch, and issue links; reuse relevant linked issues
      - write unit-test
      - run linter
    when-no-related-issue: ask user to identify an existing issue or create one with the appropriate issue skill
    new-issues: Midwess/compallm; add to https://github.com/orgs/Midwess/projects/7
    link: use .agents/skills/link-issue/SKILL.md to link issues to the PR
    missing-issue: only PR creation waits; continue authorized preparation and verification
    when-decisions-affect-related-issues: record agreed behavior, scope, acceptance criteria, and published Wiki links or commit; reuse existing notes and preserve others’ content

conventions:
  rust-visibility: |
    Keep struct fields private by default. Expose a field publicly only when callers can initialize or replace it without violating any invariant. Use constructors and methods for state that must stay consistent.
    Keep router/src/connection/mod.rs limited to module declarations and re-exports. Define Connection in entry.rs.
rust-style:
  applies-to: writing, refactoring, or reviewing Rust code
  data-and-layout: |
    Design data-first: model mutually exclusive phases as an enum rather than bool/Option soup so impossible states cannot compile.
    Keep hot structs compact and cache-friendly; move cold fields (debug metadata, error reports, startup config) out of hot structs or behind Box.
    Box rare, oversized enum variants so they do not bloat the entire enum.
    Prefer niche-optimized types (NonZero*, NonNull) and compact integer IDs over pointer-heavy graphs when appropriate.
  generics-and-dispatch: |
    Avoid monomorphization bloat and generic cascades: keep generic wrappers thin and delegate substantial logic to non-generic core structs or inner functions.
    Prefer concrete types (e.g., concrete Future/Task types, &[u8], &Path, &str) over Box<dyn Future> or unnecessary trait objects on hot paths.
    When eliminating generics safely, use enum for closed sets of types, &dyn Trait for open-ended interfaces, or fn pointers for stateless callbacks.
  functions-and-borrowing: |
    Use structs for state, reusable buffers, and invariants; never create stateless manager/utility structs.
    Use plain functions (or associated functions without &mut self) for stateless transforms and hot inner loops to avoid locking the entire struct with &mut self.
    Accept borrowed views (&[T], &str, &Path, Option<&T>) instead of owned containers (&Vec<T>, &String, &PathBuf, &Option<T>).
    Prefer explicit, straightforward control flow (for, if, match) over clever trait or iterator gymnastics when combinators obscure allocations or fight the borrow checker.
  allocations-and-hot-paths: |
    Avoid heap allocations in hot loops: reuse scratch buffers with clear(), pre-allocate with with_capacity when bounds are known, and coalesce writes/syscalls where practical.
    Reject non-matching inputs early on the fast path; avoid unnecessary UTF-8 decoding, format! keys, or intermediate Vec/HashMap allocations.
    Write panic-free, branchless inner loops (.zip(), .chunks_exact(), saturating arithmetic) so LLVM can eliminate bounds checks and auto-vectorize.
  unsafe-hygiene: |
    Isolate unsafe to the smallest possible safe abstraction; never spread raw pointers across a module.
    Every unsafe block must include a // SAFETY: comment stating the exact invariant that makes it sound.
  graphql:
    applies-to: designing, writing, reviewing, or changing schemas, resolvers, or client operations
    rules: |
      Before designing, writing, reviewing, or changing GraphQL schemas, resolvers, or client operations, read the [GraphQL design and execution rules](https://github.com/Midwess/compallm/wiki/GraphQL-guidelines)
      in full from the freshly fetched Wiki checkout (`api/GraphQL-guidelines.md`).
      This is the required project reference for GraphQL naming, lookups, inputs/results, relationships, pagination, operation composition, authorization, batching, caching, limits, and compatibility. Follow the flat-root and shared-output rules below when a reference example differs.
      Check official GraphQL guidance for uncovered cases and keep unresolved business rules explicit.
      Document the solution directly without design-reference comparisons or claims about another product's private implementation.
      Keep project documentation, examples, issue notes, and explanations in Compallm's own terms; do not name the external product used as the GraphQL design reference.

      Publish flat Query and Mutation roots: expose operations directly as root fields, such as role, roles, roleCreate, and groupCreate. Use resource-first mutation names. Keep query, mutation, input, and entity implementations organized in domain folders under api/src/graphql; root fields delegate to those domain functions. Domain query.rs and mutation.rs contain callable operation functions; do not expose their Query/Mutation namespace objects in the public schema. Nested output fields represent data and relationships and must not perform writes. The system organization-policy catalog is a system-owned root query, not an organization-owned resource. Preserve verified organization scope and authorization regardless of root shape. Keep one root mutation per request until authorization freshness for multiple writes is explicitly designed and tested; serial execution does not imply a transaction.

      Model resource data and relationships once; reuse ordinary resource queries and compose reads in one request. Let clients derive presentation values, such as selection state and counts, from complete data already fetched instead of adding specialized fields or queries. Mutation results expose the updated resource so clients can select and reconcile authoritative values. Preserve authorization, pagination, and bounded responses; derive a count from a collection only when the client has the complete collection. Prefer straightforward code over abstractions that only remove small amounts of duplication.

      Middleware configures the request database restriction once. Protected resolvers and services use the active DbContext; never create fresh per-resolver contexts or reapply user/organization restrictions. User and organization identity can coexist in one scope; each table's RLS policies consume only the fields they need. Repositories assume their caller established authority: execute through the current connection without repeating action or permission checks. Pass cursor-binding metadata from the authorized caller when pagination needs it; repositories must not inspect or prepare RLS authority. Independent authentication and explicitly public/system operations switch explicitly to DbContext::root(); transactional invalidation uses its caller’s root transaction.

      GraphQL read resolvers query the appropriate repository directly instead of adding a service that only forwards reads. Inject the repository through native FromContext projections from the existing DI. Require the appropriate verified identity and enforce Core-owned action and resource checks before returning protected data; derive organization scope from verified authority and retain PostgreSQL row security. Apply field-level authorization to sensitive relationships and fields. Keep database models and persistence conversions in PostgreSQL, and use SeaORM for repository queries. Mutations and reads requiring domain orchestration or invariants continue to use the appropriate Core service. Do not weaken authorization or expose policy source through metadata reads.

      Standardize all business query and mutation return types through api/src/graphql/base_type.rs. Return Result<Payload<T>, Error> for a single object or scalar acknowledgement, Result<Option<Payload<T>>, Error> for a lookup that may be missing, and Result<Collection<T>, Error> for a list. Payload exposes node; Collection<T> aliases Connection<T> and exposes edges { cursor node } plus pageInfo. Preserve native GraphQL errors and safe extensions; do not add success/error envelopes or duplicate per-resource Payload, Connection, or Edge structs. Derive unique wrapper names from the node GraphQL name and preserve node context, async resolution, nullability, and field-level authorization. Ordinary entity fields and relationships retain their domain shapes; do not recursively wrap every scalar or nested object. Complete lists have scoped cursors, matching start/end cursors, and false next/previous flags; paginated lists obtain truthful metadata from the PostgreSQL planner. Use From/TryFrom for domain-to-API conversion and preserve cursors and pageInfo when converting connections.

      Shared query vocabulary lives in libs/query (compallm-query). Resource-specific filter DTOs live under their API domain input.rs and derive GraphQLInputObject plus the custom compallm_query::IntoQuery macro, re-exported from libs/query-derive through the derive feature. Reuse the shared typed operation structs; do not hand-write filter-to-predicate conversion when the derive supports the shape. The derive handles field operations, recursive and/or/not groups, explicit field mappings, nested filters, and skipped metadata only. IntoQuery is object-safe and infallible; Query contains predicates only. Do not add pagination/ordering fields or corresponding derive attributes to filter DTOs.

      Expose filter, orderBy, first, last, before, after, and offset as separate GraphQL arguments where supported. Assemble Pagination inside the resolver and convert resource ordering inputs with TryFrom; pass list(query: Box<dyn IntoQuery>, pagination: Pagination, ordering: Vec<OrderBy>) to the repository. Keep those three inputs separate through PostgreSQL compilation and planning; never merge them into a query/collection input DTO. Repositories choose tables and joins, verified scope, and row caps; client inputs never supply authority or database connections. Optional query features are exposed only when their repository implementation supports them. Keep GraphQL derives behind the query crate graphql feature. Do not add placeholder operations merely to register reusable types.

      Public API documentation lives in the Wiki. GraphQL definitions live in Rust under `api/src/graphql`. Core authentication uses `libs/core/src/authentication`; GraphQL authentication uses `api/src/graphql/authentication`, separate from authorization. POST /api/graphql exposes flat session, organization, role/roles, and group/groups queries; roleCreate, groupCreate, emailSignupRequest/emailSigninRequest, emailSignupConfirm/emailSigninConfirm, sessionRefresh, and sessionRevoke mutations. Domain modules contain operation functions rather than public Query/Mutation grouping objects. Provider management/catalog operations remain pending. Follow the [transport contract](https://github.com/Midwess/compallm/wiki/GraphQL-transport) when extending request handling. Reuse shared Axum middleware under `api/src/http/middleware.rs`; its request contexts lazily parse and verify the required credential and check user-session freshness once per request. Middleware never reads GraphQL documents or maintains resolver-name policies. Each resolver requires its own verified slot before effects; public fields require no credential. The Axum route assembles the GraphQL context from HTTP request state; the endpoint extracts bounded JSON and enforces one root mutation field per selected operation, including aliases, fragments, and skipped fields, before execution; multiple reads remain allowed. Anonymous introspection exposes schema only. Resolver authentication failures use GraphQL errors with safe code/status; strict ordinary HTTP routes may still reject before the handler. Keep credential verification, freshness, and cookie renewal out of GraphQL handlers. Register the GraphQL route and its middleware explicitly in `App::before_routes`; serve Juniper GraphiQL at GET /api/graphiql only when the Loco environment is Development, targeting POST /api/graphql with subscriptions disabled; keep the HTTP entry point at `api/src/graphql/endpoint.rs`. Keep GraphQL root files limited to mod.rs, graphql.rs, endpoint.rs, base_type.rs, error.rs, and context.rs alongside domain folders. graphql.rs owns Juniper root types, schema assembly, reusable type registration, and validation-schema export; endpoint.rs owns request and operation validation plus execution. Do not split these into root query.rs, schema.rs, registration.rs, validation.rs, or operation.rs files. Reuse the existing `di::Di` as the sole service container. Construct request-local GraphqlContext from shared DI and the HTTP user, authentication, cookie delivery, and authorization contexts. Apply automatic user-renewal/clearing cookies only if a resolver consumes user authority; explicit cookies override renewal. Project these narrow dependencies with native FromContext; identity accessors reject the wrong credential kind. COOKIE delivery defaults in Rust; explicit null is rejected by Validify. Implement Juniper `FromContext<Di>` service projections and delegate request-context projections to DI. Resolvers request individual services/access through `#[graphql(context)]` parameters; they never receive DI, call global DI, or construct services. Do not add a duplicate Services container. Use #[graphql_object] on impl blocks. Each entity owns query.rs for read functions, mutation.rs for write functions, type.rs for entity structs and field implementations, and input.rs for input DTOs. Shared schema roots expose flat fields that delegate to these domain implementations; keep authentication logic in authentication. GraphQL type names must be unique. Role/group lists currently return complete Collection outputs without pagination arguments. Portal uses generated Houdini operations with per-request cancellation and safe GraphQL error handling. Never replay authentication writes automatically. `cargo run -p compallm-api -- generate` exports Juniper SDL and Rust validation JSON Schema, generates Houdini operation artifacts/types/stores, emits shared Zod validators/input guards and inferred form-value aliases, and builds the contract package without starting the app or executing migrations. Input DTOs derive Validify plus ExportValidation from `libs/validation-derive`; custom validators provide sibling metadata functions. Unsupported rules fail export. Author operations/fragments beside consumers or in the shared contract operation folder. Houdini is the sole generator of API models. Validation export emits runtime rules/constraints and inferred FormInput/FormOutput aliases; do not recreate separate API interfaces or the contract/types barrel. Generation checks all validation metadata against registered SDL definitions and rejects metadata absent from GraphQL. All API types come from Houdini; do not add retained TypeScript API snapshots or a preview contract export. Compose UI form helpers from generated validators and constraints. Regenerate tracked artifacts when Rust contracts change; never edit generated files or duplicate rules in UI code. Export only actual input definitions under `api/src/graphql`; do not create a parallel API contract DTO tree. Register reusable auth/provider input and catalog types in the Juniper schema without placeholder operations. Type registration does not expose executable queries/mutations. ContextTokens maps explicitly to TypeScript number and positive-u32 validation metadata. Use generated string session identities and uppercase API enums; local UI drafts may derive lower-case labels and convert them at submission. Never publish the Wiki automatically from startup, builds, or generation.

  architecture:
    style: pragmatic domain-driven design
    core:
      owns: connection lifecycle trait, domain invariants
      never: depend on SeaORM or Postgres; contain database models or connection types
      query-schema: define shared filter operations, scalar representations, ordering, pagination, and connection types in libs/query; use the agreed filter/orderBy and first/last/before/after/offset schema; keep GraphQL derives behind the graphql feature; libs/query also owns object-safe IntoQuery (Box<Self> receiver), concrete predicate-only Query, named-field predicates, and operation enums; IntoQuery conversion is infallible and derives filters only; pass query, Pagination, and Vec<OrderBy> as separate list parameters; do not embed pagination or ordering in filter DTOs; API inputs derive conversion directly without target markers or field enums; Core may consume that contract without GraphQL or database dependencies; keep domain repository contracts under core/persistent
    postgres:
      depends-on: Core
      owns: SeaORM connections, transactions, models, queries, persistence conversions, concurrency guards
      implements: Core connection lifecycle trait
      repository-reads: preserve explicit domain persistence methods such as find_by_email and find_by_id; use libs/query IntoQuery for database-independent read descriptions; derive input conversion with compallm-query-derive under libs/query-derive, re-exported by the query crate derive feature; PostgreSQL blanket IntoSeaQuery resolves named fields against the caller-selected SeaORM entity without manual mappings; repositories can accept Box<dyn IntoQuery> while remaining callable through dyn; translate predicates and forward size/offset pagination without executing; use plan_page(base_select, pagination, ordering, max_rows, verified_scope) for stateless cursor and backward pagination, then fetch through the scoped connection; the base selection must return unique entities with all ordering columns; cursor scope must cover verified authority and trusted predicates; cursors are encoded data and never grant authority; keep scoped SeaORM execution and domain mapping in PostgreSQL; do not add shared Repository, Queryable, or QueryDefinition traits or forwarding macros
    avoid: strict Clean Architecture layers, generic network traits, custom units of work
    except: concrete requirement
    connection-contexts: scoped

  http-listener:
    owns: API dual-stack binding under api/src/http/listener.rs
    restart: enable address reuse on Unix so recently closed connections do not move the API to another port; never enable port reuse between live listeners
    fallback: scan upward only for AddrInUse; propagate other socket errors; keep the frontend on its configured strict port (default 4186)

  cancellation:
    use: hero::cancellation::CancellationToken and FutureExtension::with_cancel for cancellation and timeouts
    propagation: derive child tokens from the current scope; observe cancellation around asynchronous work; use Hero token timers for deadlines
    futures: apply with_cancel directly to existing futures, including SDK send and stream reads; do not wrap them in async blocks solely to attach cancellation
    never: custom bounded wrappers or tokio::time::timeout for cancellation

  integrations:
    use: concrete clients, reused pools, bounded timeouts
    never: hold database transactions across email or HTTP calls

  portal-responsiveness:
    applies-to: API requests, response processing, permissions, and growing Portal collections
    rules: |
      Diagnose visible loading or scrolling flicker with a browser performance trace. Attribute main-thread tasks, frame gaps,
      Svelte update time, mounted rows, and worker messages before changing code; measure the same interaction again.
      Keep the request progress animation as a visual reference, and investigate application work in every build environment.
      Review budgets for collections are no attributable task over 50 ms and incremental render p95 at or below 5 ms; these are
      measurement targets, not guarantees that a single synchronous update can be interrupted.

      Reuse the shared GraphQL client and request-activity tracking. Parse each response once while retaining safe HTTP/GraphQL
      error handling, cancellation, and authentication checks. Request bounded pages and only needed fields; cancel obsolete reads,
      ignore stale results, and retain confirmed data on recoverable failures. Never replay authentication or uncertain writes.
      Reconcile successful mutations from confirmed results without reloading an entire directory when a targeted update suffices;
      preserve unchanged record identities, loaded cursors, drafts, and scroll position.

      Keep data-backed page shells and section geometry mounted during initial loading. Use the shared Svelte
      LoadingRegion/Skeleton pattern in libs/storybook and follow its AGENTS.md. Initial reads show inert placeholders;
      refreshes retain confirmed data, drafts, focus, and scroll. Never initialize validation/autosave from placeholders,
      infer loading from empty values, or show an empty state before a successful response. The app loading controller
      provides isolated page/section scopes; only startup operations use its global overlay.

      Use the shared data-driven Table/List collection primitives for growing collections, and follow libs/storybook/AGENTS.md
      and https://github.com/Midwess/compallm/wiki/Portal-rendering. Keep the existing page scroll owner, table layout, keyboard
      behavior, and focused/open editors.
      Use the shared yieldToBrowser/processInSlices for cancellable application work; yield between bounded batches, knowing that
      yielding cannot interrupt expensive individual work or synchronous updates. Keep option rendering and option-specific permission
      checks lazy. Reuse the permission controller's deduplicated worker batching; unknown or stale permission facts remain denied,
      and authorization is still enforced by the API and Core.

  database:
    identity-columns: |
      Use PostgreSQL BIGINT for numeric IDs and their foreign keys. Use SeaORM big_integer() in migrations and i64 in persistence models. Check conversions for positive application IDs. Imported unsigned catalog resource IDs use a lossless signed bit representation; do not truncate or renumber them. Keep opaque UUIDs and external text identifiers in their native types. Use NUMERIC for exact decimal values such as prices, not for numeric identities.
    repository-queries:
      must: SeaORM syntax
      never: raw SQL
    generic-created-at-updated-at:
      never: add to migrations or matching models
      except: timestamp required by a concrete business rule
    transaction-macro:
      when: grouping multiple update commands only
      before: perform prerequisite queries outside the transaction
      end: as soon as possible while maintaining correctness

  conversions:
    must: From or TryFrom instead of standalone mappers
    multiple-inputs: tuple source; destructure in try_from
    orphan-rules: local wrapper when tuple conversion for a foreign domain type is prohibited; convert wrapper into domain type
    never: custom conversion trait
    persistence: PostgreSQL crate

  validation:
    source: Rust
    library: Validify for HTTP normalization and existing shared domain validation; repository query and list-option types do not use Validify
    rules: define in Rust; export to shared contract for Portal and Storybook
    field-errors: share codes, parameters, and messages through the same path when implemented
    detailed-error-message-generation: deferred
    UI: no independent validation messages or error tooltips as part of rule integration

```

## Portal and Storybook

`portal` and `libs/storybook` are the official Svelte projects. React references and Genql are removed.
SvelteKit uses adapter-node SSR. Rust/Axum owns `/api` and streams other requests to Svelte on the API-configured
strict frontend port (default 4186). Rust remains authoritative for business operations. Server loads use request-local
fetch/cookies and generated artifacts; never share user state or configure the global browser transport during SSR.
Create component-local controllers, seed serializable server results before render, and start browser effects on mount.

Author queries and fragments
beside their consumers when features are migrated; the complete migration operation set lives in
`libs/contract/houdini/operations`. Generate operation types, schema input types, stores, and artifacts through the shared
`libs/contract` package. Rust remains authoritative for the exported SDL, validation, normalization, defaults,
messages, and business invariants. Use the existing generated Zod contracts for forms. Never hand-edit generated files
or create parallel API interfaces. The Cargo `generate` command generates Houdini and validation contracts; install the contract package's
dependencies first. Node 24.13+ is required. Vite transforms documents; rerun generation after document edits.

The Svelte UI library owns Tailwind foundations and six palettes. Keep theme definitions shared within the active
projects, source scanning explicit, preview-only utilities outside production library CSS, and Storybook offline.
Retain the existing form, loading, collection, permission, cancellation, accessibility, and design contracts when
migrating features.
Validate with formatting checks, Svelte/TypeScript checks, builds, and manual inspection; add no Storybook automated
interaction or browser test suites. Public resources live in `portal/static`; Storybook serves the provider artwork from
that directory without contacting application services. Keep source/checksum attribution with the assets. Existing Rust-backed
features are integrated; implementing additional business operations still requires a feature task.
