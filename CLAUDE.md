# mcp-meteo

Local stdio MCP server (Rust, rmcp) for weather forecasts from public data: several models cross-checked through Open-Meteo, ensemble spreads, Météo-France vigilance alerts.

- Docs, comments and commit messages in English. Conventional Commits (`feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `ci:`, `chore:`).
- Keep it light: single-threaded Tokio runtime, no background tasks, no polling, no new heavy dependencies (no chrono, no tz database, no GRIB decoder: Open-Meteo answers in local time and in JSON).
- API knowledge lives in `docs/weather-apis.md`: update it whenever an endpoint or a behaviour is verified (🔍 → ✅, with the date).
- The repository is public and says nothing of where its author lives: no real home coordinates, town, postcode or département in code, tests, fixtures, docs or commit messages. Examples use big cities (Paris, Lyon…). The default place only ever comes from `METEO_DEFAULT_PLACE`, the solar panels from `METEO_SOLAR_ARRAYS`: examples use made-up installations.
- Coordinates are rounded to 0.01° before they leave the machine (`util::round2`).
- Read-only: only `GET`s. The Météo-France key travels in the `apikey` header, never in a URL; never log or return it; reqwest errors go through `without_url()`.
- Tool outputs: compact JSON, readable keys with units (`temp_max_c`, `rain_mm`, `gusts_kmh`), numbers rounded to one decimal. A value never comes alone: `value` with its `models` range and, when there are enough members, `p10_p90`.
- Cross-check models, not APIs: a model listed twice (a `seamless` chain and one of its members, or the same model behind another provider) fakes agreement.
- `confidence` is a documented rule of thumb (`forecast::confidence`), not a probability: change its thresholds there and in the README together.
- `get_solar` is a deliberately simple estimate (irradiance on the plane × kWp × one performance ratio): say what it ignores rather than pile up corrections nobody can check.
- A tool is only built on an endpoint once its real answer has been seen with `--call`.
- Be a polite client: answers are cached in memory (10 min forecasts and vigilance, 30 min ensembles, a day for geocoding).
- A new tool goes in `server.rs` (router and `run`), in `mcpb/manifest.json` and in the README table.
- The crate is a library (`lib.rs`) and a binary: `main.rs` only holds the CLI and the stdio transport. The library never reads the environment on its own (`Config::from_env` is the binary's; a host starts from `Config::default()`).
- Before committing: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
