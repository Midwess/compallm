# Compallm

Compallm gives teams one workspace for multiple LLM providers, with governed API access, chat, and knowledge notebooks.

## Development

Run the Rust API and SvelteKit Portal directly on macOS or Linux. You'll need stable Rust, a C toolchain and OpenSSL development libraries, Node.js 24.13 or newer, pnpm, and Docker Compose.

Run these commands from the repository root.

1. Start PostgreSQL, MailDev, and RustFS.

   ```sh
   docker compose up -d --wait postgres maildev s3
   cargo run --locked -p compallm-api -- storage setup
   ```

2. Install the frontend dependencies, build the shared packages, and start Portal on port `4186`.

   ```sh
   pnpm install --frozen-lockfile
   pnpm --dir libs/contract run build
   pnpm --dir libs/storybook run build
   pnpm --dir portal run dev
   ```

3. In a separate terminal, start the API.

   ```sh
   cargo run --locked -p compallm-api -- start
   ```

Open [http://localhost:3000](http://localhost:3000). The API proxies Portal on the same origin. If the API uses another port, restart Portal with `RUST_API_ORIGIN` set to the API's actual URL.

## Documentation

- [Product overview](https://github.com/Midwess/compallm/wiki/Product-overview)
- [Deployment and configuration](https://github.com/Midwess/compallm/wiki/Setup)
- [Portal architecture](https://github.com/Midwess/compallm/wiki/Portal)
- [Database schema viewer](db_scheme/dbml.html)

## License

Compallm is source available under the [Elastic License 2.0](LICENSE). See [NOTICE](NOTICE) for attribution and third-party licenses.
