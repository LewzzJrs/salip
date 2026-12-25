# salip

[![CI](https://github.com/LewzzJrs/salip/actions/workflows/ci.yml/badge.svg)](https://github.com/LewzzJrs/salip/actions/workflows/ci.yml)

salip is a local reverse proxy that finds front-end bugs caused by API responses arriving out of order.

Say a user types "ban" and then "bandung" into a search box. The page sends two requests. If the response for "ban" arrives last, a page that renders every response shows the wrong results. On a fast local server the responses almost always arrive in order, so the bug stays hidden until production.

salip sits between the browser and your server and delays selected responses on purpose. The same seed always selects the same requests, so you can repeat a failure.

## Install

You need a recent stable [Rust toolchain](https://rustup.rs).

```sh
cargo install --git https://github.com/LewzzJrs/salip
```

## Try the demo

The repository includes a city search page with this exact bug. Clone it and start the demo server:

```sh
git clone https://github.com/LewzzJrs/salip
cd salip
cargo run --example demo
```

In a second terminal, let salip hunt for the bug:

```sh
cargo run -- hunt --target http://localhost:3000 --out bug.json -- cargo run --example demo_check
```

The output includes:

```text
seed 13: passed
seed 14: failed twice, held 1

bug found with seed 14, caused by holding:
  GET /api/search?q=ban #1
plan saved to bug.json
replay it with:
  salip replay --target http://localhost:3000/ --path /api --plan bug.json
```

salip exits with code 1 when it finds a bug, so Cargo also prints a "process didn't exit successfully" line. That is expected.

To see the bug yourself, replay the plan and open http://127.0.0.1:4141:

```sh
cargo run -- replay --target http://localhost:3000 --plan bug.json
```

Type "ban", then add "dung" within 400 ms. The box says "bandung" and the page lists the results for "ban".

## Commands

### run

```sh
salip run --target http://localhost:3000 --path /api --seed 42
```

Starts the proxy on http://127.0.0.1:4141. Open that address instead of your server. The seed decides which responses are held. Without `--seed`, salip holds nothing and releases responses in the order the requests arrived.

### replay

```sh
salip replay --target http://localhost:3000 --path /api --plan bug.json
```

Starts the proxy and holds only the requests listed in the plan.

### hunt

```sh
salip hunt --target http://localhost:3000 --path /api --seeds 50 --out bug.json -- npx playwright test
```

Runs your test command again and again, with a different seed each time. The command must send its requests to the address in the `SALIP_URL` environment variable. In Playwright, for example:

```ts
export default defineConfig({
  use: { baseURL: process.env.SALIP_URL ?? "http://localhost:3000" },
});
```

A hunt works like this:

1. salip runs the command without holding anything. If it fails, the hunt stops, because response order is not the cause.
2. salip tries seed 1, 2, 3, and so on. A non-zero exit code counts as a failure.
3. salip repeats a failure once. If it does not fail again, salip marks the seed as flaky and moves on.
4. salip removes holds one at a time and keeps each removal that still fails, until no hold can be removed.
5. salip saves the remaining holds to the `--out` file.

Test output is shown only for the first run. Use `replay` to investigate a failure.

| Exit code | Meaning |
| --- | --- |
| 0 | No bug found |
| 1 | Bug found, plan saved |
| 2 | Error, such as a command that could not start |

## Options

These options work with every command.

| Option | Default | Meaning |
| --- | --- | --- |
| `--target` | required | Server that receives the requests |
| `--port` | `4141` | Local port the proxy listens on |
| `--path` | `/api` | Only requests whose path starts with this prefix are scheduled |
| `--window` | `400` | Close a batch after this many milliseconds without a new request |
| `--max-wait` | `5000` | Longest time in milliseconds a batch stays open, and then waits for responses |
| `--gap` | `30` | Delay in milliseconds between released responses |

## How it works

Requests that match `--path` join the open batch. The batch closes when no new request arrives within `--window`. Once every response in the batch is ready, salip releases the responses that are not held, then the held ones, each group in arrival order.

Everything else passes straight through, including `OPTIONS` requests and `text/event-stream` responses.

Each request is identified by its method, path, query, and how many times it has been seen since salip started, for example `GET /api/search?q=ban #1`. Reloading the page produces `#2`, so restart salip to repeat a run from the beginning.

If a response is still missing after `--max-wait`, salip logs a warning, releases the others, and forwards the late one as soon as it is ready. Requests cancelled by the browser leave the batch.

## Plan files

A plan is a small JSON file:

```json
{
  "version": 1,
  "hold": [
    "GET /api/search?q=ban #1"
  ]
}
```

Plans never contain headers, cookies, or bodies. They do contain full request URLs, so check the query strings for private data before you share one.

## Limitations

- WebSocket connections are not supported.
- salip reads each scheduled response completely before releasing it. Streams other than `text/event-stream` are delivered only once they end.
- Identical requests sent at the same moment may swap their numbers between runs.
- `hunt` has no time limit for the test command. A command that hangs also hangs the hunt.
- Git Bash on Windows rewrites `/api` to a folder path. Use PowerShell, or leave out `--path` when the default is right.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## License

[MIT](LICENSE)
