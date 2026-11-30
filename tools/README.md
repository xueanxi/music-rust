# tools — verification scripts

PowerShell 5.1, no external modules, no admin rights. Run from anywhere; every script
resolves the repository root from its own location. No GUI window is ever created.

## `verify.ps1` — single entry point

```
powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify.ps1 [-Quick | -Full | -Coverage]
```

The **first step is always the disk preflight**: the drive holding the Cargo target dir
(`CARGO_TARGET_DIR` if set, otherwise the repo drive) must have **≥ 5 GB free**; otherwise
the script exits 1 before touching Cargo. A full disk makes rustc fail with
`IO failure on output stream` and leaves a half-written `target/`.

| Invocation | Runs |
|---|---|
| *(none)* | `cargo metadata --locked` → `fmt --check` → `clippy -D warnings` → `test --workspace` |
| `-Quick` | metadata → fmt → clippy (no tests) |
| `-Full` | metadata → fmt → clippy → tests → `coverage.ps1` |
| `-Coverage` | `coverage.ps1` only (preflight still runs) |

Exit codes: `0` selected tier passed; `1` any check failed (including low disk); `2`
conflicting switches (`-Quick -Full` etc.).

## `coverage.ps1` — line-coverage gate

```
powershell -NoProfile -ExecutionPolicy Bypass -File tools/coverage.ps1 [-Update] [-SelfTest]
```

Default run:

1. `cargo llvm-cov --workspace --all-targets --lcov --output-path target/coverage.lcov`
   (`--workspace` is mandatory; never run one crate).
2. Parses lcov `SF:` / `DA:` records directly. Paths are normalized `\` → `/` and compared
   case-insensitively; the same file appearing in several records is merged (a line counts
   as covered if any record hit it).
3. **Positive whitelist** in `coverage-whitelist.txt`: every entry must have an lcov record
   and 100% line coverage. A missing record is a failure (catches a rename that would
   silently disable the gate); an entry matching several distinct files is also a failure
   (ambiguous, fail closed). Uncovered line numbers are printed.
4. Global line percentage must be ≥ 90 (`-MinGlobal`).
5. If `coverage-baseline.json` exists, the global percentage must not drop by more than
   0.5 points (`-MaxDrop`). A missing baseline is a warning, not a failure; create it with
   `-Update` after the gate is green.
6. Prints a per-file table (`lines covered/total (pct)` + status), the whitelisted subtotal,
   the global total, and how many non-whitelisted files/lines were ignored.

`-Update` rewrites `coverage-baseline.json` (global + per-file lines, UTC timestamp). It is
an explicit action: the gate result and exit code are unchanged, so updating during a red
run does not make it green.

`-SelfTest` parses `tests/sample-100.lcov` (backslash + upper-case path) and
`tests/sample-90.lcov`, and asserts: 100% passes, 90% fails, a whitelisted file with no
lcov record fails. It does not invoke Cargo.

Exit codes: `0` gate passed; `1` whitelist / global / baseline / cargo failure; `2`
coverage tool missing (`cargo` not on PATH, or `cargo-llvm-cov` not installed —
`cargo install cargo-llvm-cov`).

### The one rule

**Never widen `coverage-whitelist.txt` to make a red gate green.** The whitelist is a
positive guarantee, not an exclusion list. Adding/moving/removing an entry requires
updating `docs/testing.md` §2 with the reason and supplying a table-driven test list
(test name ↔ branch) for the file. Same for `coverage-exclude.txt`; exclusions are limited
to the paths listed in §2 and are E2E-only.

## `coverage-baseline.json`

Committed once the first green run exists. Shape:

```json
{
  "schema": 1,
  "generated_at": "2026-11-30T12:00:00Z",
  "metric": "lines",
  "command": "cargo llvm-cov --workspace --all-targets --lcov --output-path target/coverage.lcov",
  "global": { "covered": 900, "total": 1000, "percent": 90.0 },
  "files": { "crates/music-core/src/model.rs": { "covered": 40, "total": 40, "percent": 100.0 } }
}
```

Do not hand-edit it (except resolving a merge conflict by re-running `-Update` and
reviewing the delta). A drop > 0.5 points fails; a rise is fine but should be refreshed
opportunistically.

## `tests/`

- `sample-100.lcov` — 3/3 covered, `D:\Repo\Sample100\Src\Lib.RS` (normalization fixture).
- `sample-90.lcov` — 18/20 covered (90%), two uncovered lines (failure fixture).

## `docs/memory-log.md`

Template for the §7 memory baseline: frozen baseline-machine header (hostname, CPU,
GPU/driver, Defender state), ledger columns, one empty row. Regenerate with
`tools/mem-baseline.ps1` (memory gate; same repo root, no GUI). Never edit historical
numbers by hand; a new machine gets a new annotated section.
