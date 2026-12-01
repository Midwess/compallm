# Compallm

Compallm gives teams one workspace for multiple LLM providers, with governed API access, chat, and knowledge notebooks.

## Development

The Rust backend is built and run on Linux. On Apple Silicon macOS, use Lima. Start the backing services and Portal on the Mac before running the backend.

Run these commands from the repository root.

1. Install Lima.

   ```sh
   brew install lima
   ```

2. Create the Debian VM.

   ```sh
   limactl start --tty=false --name=compallm-dev --mount-only="$PWD" ./lima.yaml
   ```

3. Run the backend.

   ```sh
   limactl shell --start --workdir "$PWD" compallm-dev cargo run --locked -p compallm-api -- start
   ```

Repeat step 3 for an existing VM. Open [http://localhost:3000](http://localhost:3000).

## Documentation

- [Product overview](https://github.com/Midwess/compallm/wiki/Product-overview)
- [Deployment and configuration](https://github.com/Midwess/compallm/wiki/Setup)
- [Portal architecture](https://github.com/Midwess/compallm/wiki/Portal)
- [Database schema viewer](db_scheme/dbml.html)

## License

Compallm is source available under the [Elastic License 2.0](LICENSE). See [NOTICE](NOTICE) for attribution and third-party licenses.
