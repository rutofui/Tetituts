# Working on one Tetituts change

## Inputs

- Working files depend on the change. Use the relevant row in `docs/map/effects/CONTEXT.md` or the code table in `CONTRIBUTING.md`.
- Reference for project conventions and tests is `CONTRIBUTING.md`. For shared interfaces, consult `docs/kontrak/README.md`.

## Process

1. Check `git status --short`. Follow one route to the owning implementation and its nearest test. Keep existing work intact.
2. Trace the affected callers and change the smallest coherent set of files. Follow the [contribution guide](CONTRIBUTING.md#find-the-code-for-a-change) for English comments, documentation and UI wording.
3. Run the relevant [checks](CONTRIBUTING.md#build-and-test) from the repository root. Use the crate's own manifest for desktop or platform work. For a change in ownership or flow, [refresh the affected map entries](docs/map/CONTEXT.md).

## Outputs

The working tree holds the patch, its tests and any changed fixtures or documentation. Use [hardware records](docs/gerbang/README.md) for physical observations. Local drafts and build output stay in ignored directories.

## Check

A reviewer compares the diff and test results with the requested behavior, including a failure or recovery case when applicable. Report the commands run and any platforms, devices or routes still untested.
