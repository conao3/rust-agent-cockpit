# Required check execution time

One measured opportunity in the frontend-build job of .github/workflows/required-check.yml. Run `pnpm test --pool=vmThreads` to amortize repeated jsdom setup while retaining separate file contexts. The default pool reported 19 jsdom creations in the first run. All runs passed 89 tests in 19 files.

| Linux VM, Node 26.15.1, pnpm 12.9.0 | Wall seconds in run order                        | Median   |
| ----------------------------------- | ------------------------------------------------ | -------- |
| pnpm test                           | 8.619330, 7.134946, 6.997929, 6.442089, 7.507431 | 7.134946 |
| pnpm test --pool=vmThreads          | 3.689885, 2.524250, 3.019291                     | 3.019291 |

Estimated saving **4.116 execution seconds per frontend job**. Measurements include pnpm startup and exclude installation and queue wait. Default runs preceded alternative runs, so warm caches may favor the alternative. Confirm on hosted runners and check VM module memory and cross-realm errors before adopting. Parallel jobs can mask this saving in total PR latency.

## Other checks

- The backend already uses rust-cache for src-tauri. setup-node caches the pnpm store by lockfile. No single-job flag was found.
- Nix has no explicit cross-run store cache. flake.nix also runs cargo-test in a separate dependency environment and enables treefmt alongside the explicit format step. Preserve Lean and verify equivalent coverage before consolidating. No measured savings claimed here.
- Workflow concurrency and job timeout-minutes are absent. Consider cancelling superseded PR runs by PR number and deriving timeouts from observed job durations. These save zero seconds on a normal completed run.
- No action changes or actions.lock update needed.
