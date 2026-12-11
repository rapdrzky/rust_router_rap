# End-to-end tests

Playwright drives the real gateway: `e2e/run.sh` builds the web apps (when
`out/static/index.html` is absent) and `raprouter`, boots an isolated instance
on `127.0.0.1:20228` with state under `/tmp/rr-e2e`, and runs the specs.

```bash
npx playwright install --with-deps chromium   # once per machine
npm run test:e2e                              # full suite
npm run test:e2e -- 03-owner-signin           # filter by title/path
```

The owner password defaults to `e2e-owner-password`; override it with
`E2E_OWNER_PASSWORD`. The runner stores only its PBKDF2 verifier in
`RR_DASHBOARD_PASSWORD`. Playwright artifacts (traces, failure screenshots)
land in `/tmp/rr-e2e/test-results`; the server log is `/tmp/rr-e2e/server.log`.

The CI `e2e` job in `.github/workflows/ci.yml` is disabled (`if: false`)
because the other jobs do not install browsers. Remove that line after adding
`npx playwright install --with-deps chromium` to the job.
