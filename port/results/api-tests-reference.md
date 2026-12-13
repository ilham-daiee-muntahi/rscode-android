# vscode-api-tests on the reference build (1.150.0, untouched)

Command, on the Mac Studio in `~/Developer/vscode-ref-1.150.0` (milestone 29; 1.148.0 gave 362/46/0 in `~/Developer/vscode-ref-1.148.0`, 1.147.0 356/46/0): `SHELL=/bin/bash ./scripts/test-integration.sh --suite api-folder` and `--suite api-workspace` (Electron 43.8.13 dev build from `npm run electron`), run from the checkout's real path (`cd "$(pwd -P)"`): `~/Developer` is a link to another volume, and from the linked path the workspace tests that compare `vscode.workspace` paths with `__dirname` fail (api-folder 3, api-workspace 4).

| suite | passing | pending | failing |
|-------|---------|---------|---------|
| api-folder | 362 | 46 | 1 |
| api-workspace | 4 | 0 | 0 |

`SHELL=/bin/bash` is required on the Studio: under its fish login shell, tests fail on the environment, not the product (the terminal tests capture fish's prompt or time out). The one failure, `vscode API - window` "active editor not always correct... #49125", failed in both runs of 2026-12-12; a second run also timed out the CDP golden scenario (`browser.cdp.test.ts`, removed). 1.150.0 adds one test to the folder suite (409 against 408), and its `workspace.test.ts` reads `isAgentManaged` (Agents mode, answered `false` by the port).

The port is held to 319/27/0 (folder): the suites and tests of features removed by decision (port/notes.md) leave the target. Counted from the bash run's log, top-level suites:

| suite | passing | pending |
|-------|---------|---------|
| chat | 5 | 3 |
| chat - browser tools | 11 | 1 |
| chat - run_in_terminal | 3 | 12 |
| lm | 5 | 0 |
| vscode API - browser (integrated browser, removed) | 17 | 3 |
| vscode API - browser CDP (integrated browser, removed) | 1 | 0 |
| vscode API - env: `env.remoteName` (asserts the removed `vscode.github-authentication` sign-in extension is installed) | 1 | 0 |
| total | 43 | 19 |
