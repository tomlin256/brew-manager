# Python's `__pycache__` writes start no check

Closes [#25](https://github.com/tomlin256/brew-manager/issues/25).

Status: 2026-12-22. Done: step 1 has landed and the Done check passes.

## Goal

A write to a `__pycache__` folder, or to anything in one, starts no check. An install, upgrade, removal or pin still does.

## What the probe found

On 2026-12-22, with real FSEvents in a scratch copy, on a temporary prefix. The probe made a `__pycache__` folder under `Cellar/python@3.14/…/json`, wrote `a.pyc.1` in it, renamed that to `a.pyc` as Python does, and removed the folder.

| Filter | Changes passed on |
|---|---|
| Today's | 6: the `__pycache__` folder itself, `a.pyc` and `a.pyc.1`, twice each |
| With the design below | 0 |

FSEvents names only the folder and its files, never the folder above, so a filter on the path is enough.

## Design

`watch::is_relevant` also returns false when a component of the path below the prefix is exactly `__pycache__`. Only components below the prefix count, so a prefix that is itself under such a folder is still watched. An overflow (`Rescan`) or a watch error still starts a check.

## Step 1: the filter

Work, in `src/watch.rs`: `is_relevant`, its doc comment, and the module doc's list of what is filtered out.

Tests:

- Unit, `other_changes_are_not`: add a `__pycache__` folder under `Cellar/python@3.14`, and a `.pyc` file in it.
- Unit, `package_changes_are_relevant`: add a `.py` file beside such a folder, `Cellar/python@3.14/3.14.11`, and a name that only contains the word (`Cellar/x/1.0/__pycache__.txt`).
- Unit, new `a_prefix_under_a_pycache_folder_is_still_watched`.
- Unit, `an_event_counts_by_its_first_relevant_path`: an event naming a `.pyc` file and then `Cellar/wget` counts, by `Cellar/wget`.
- Real FSEvents, `tests/watch.rs`, new `pycache_writes_are_dropped_and_a_cellar_file_passes`: the probe's writes, then `Cellar/wget`; no change before that one is under `__pycache__`. No sleeps: it blocks until the last change arrives, as the other tests there do.

Done when: the new cases fail without the filter and pass with it, the gate is green, and `fix(#25): …` is committed and pushed.

## Done check

With the build installed (`cargo xtask install`, on Rob's go-ahead), import a module whose `.pyc` is missing with Homebrew's Python. `brew-manager.log` gets no `check (HomebrewChanged)` line in the minute after.

## Self-review

| Risk or assumption | Answer |
|---|---|
| A package change is missed because it is under `__pycache__` | An install, upgrade or removal also adds or removes the version's folder, `Cellar/<name>/<version>`, which still counts |
| `.pyc` files written elsewhere | Python 3 caches imports only under `__pycache__`; a `.pyc` beside its source comes from `compileall -b`, and still counts |
| Another program writes its own cache into `Cellar/` | Not covered: the log showed only Python's |
| FSEvents overflows during many `.pyc` writes | One check, as now: what was dropped is unknown |

## Outcome

Built as designed, in `ecb753e`. The gate was green on the Mac. With the filter taken out in a scratch copy, `other_changes_are_not`, `an_event_counts_by_its_first_relevant_path` and `pycache_writes_are_dropped_and_a_cellar_file_passes` fail.

Done check, on 2026-12-22 with the build installed: at 18:07:19Z Homebrew's Python 3.14 wrote two `.pyc` files into its `Cellar/` folder. By 18:08:24Z the log had no check after the one at start.
