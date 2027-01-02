# Compallm

Compallm gives teams one workspace for multiple LLM providers, with governed API access, chat, and knowledge notebooks.

## Development

Run the Rust API and SvelteKit Portal directly on macOS or Linux. You'll need stable Rust, a C toolchain and OpenSSL development libraries, Node.js 24.13 or newer, pnpm, and Mocker.

Run these commands from the repository root.

1. Start Vanguard, PostgreSQL, MailDev, RustFS, SlateDB, and Defuse. The local broker build uses the sibling checkout at `../defuse`.

   ```sh
   mocker compose up -d --wait
   cargo run --locked -p compallm-api -- storage setup
   ```

2. Build the Vanguard SDK from the sibling checkout at `../vanguard-proxy`, install the frontend dependencies, build the shared packages, and start Portal on port `4186`.

   ```sh
   npm ci --prefix ../vanguard-proxy/sdk-ts
   npm --prefix ../vanguard-proxy/sdk-ts run build
   pnpm install --frozen-lockfile
   pnpm --dir libs/contract run build
   pnpm --dir libs/storybook run build
   pnpm --dir portal run dev
   ```

3. In a separate terminal, start the API.

   ```sh
   cargo run --locked -p compallm-api -- start
   ```

Open [http://localhost:8080](http://localhost:8080). Vanguard serves Portal at `/`, Compallm API routes at `/api`, and LLM routes at their existing `/v1`, `/v1beta/models`, and `/api/chat` paths.

SlateDB stores LLM usage and runs in Compose. The API reaches it through Vanguard on port `8082` and sends `SLATEDB_PASSWORD` as `Authorization: Bearer <password>`. Both default to `shh` in development; set your own value in production. After changing `slatedb/`, rebuild it with `mocker compose up -d --build slatedb`. To run it with `cargo run -p slatedb-grpc` instead, stop the Compose service first, because only one process can write to the database.

The router first writes usage to files in `USAGE_WAL_DIR` and sends them to SlateDB every 3 seconds, so usage survives an API crash or a SlateDB outage. The default is `.dev/usage-wal` in development and `/var/lib/compallm/usage-wal` in production. In production, put it on a disk that survives restarts, and give each API process its own directory. Once the files reach `USAGE_WAL_MAX_BYTES` (1 GiB by default), the router logs an error and drops new usage until SlateDB catches up. A file ending in `.damaged` holds records that could not be read or stored; the router keeps it for inspection.

Vanguard admin listens on `8081`. Defuse Web uses `http://localhost:8090`.

## Documentation

- [Product overview](https://github.com/Midwess/compallm/wiki/Product-overview)
- [Deployment and configuration](https://github.com/Midwess/compallm/wiki/Setup)
- [Portal architecture](https://github.com/Midwess/compallm/wiki/Portal)
- [Database schema viewer](db_scheme/dbml.html)

## License

Compallm is source available under the [Elastic License 2.0](LICENSE). See [NOTICE](NOTICE) for attribution and third-party licenses.
