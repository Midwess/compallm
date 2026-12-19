# Compallm

Compallm gives teams one workspace for multiple LLM providers, with governed API access, chat, and knowledge notebooks.

## Development

Run the Rust API and SvelteKit Portal directly on macOS or Linux. You'll need stable Rust, a C toolchain and OpenSSL development libraries, Node.js 24.13 or newer, pnpm, and Mocker.

Run these commands from the repository root.

1. Start Vanguard, PostgreSQL, MailDev, RustFS, and Defuse. The local broker build uses the sibling checkout at `../defuse`.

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

Vanguard admin listens on `8081`. Defuse Web uses `http://localhost:8090`.

## Documentation

- [Product overview](https://github.com/Midwess/compallm/wiki/Product-overview)
- [Deployment and configuration](https://github.com/Midwess/compallm/wiki/Setup)
- [Portal architecture](https://github.com/Midwess/compallm/wiki/Portal)
- [Database schema viewer](db_scheme/dbml.html)

## License

Compallm is source available under the [Elastic License 2.0](LICENSE). See [NOTICE](NOTICE) for attribution and third-party licenses.
