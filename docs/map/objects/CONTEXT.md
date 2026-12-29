# Objects and their direct dependencies

## Inputs

- Working inputs are the owning type and its direct callers. Select a cluster from `../AGENTS.md` and use the card’s `entity` path.
- Reference files are `../_meta/schema.md` and `../_templates/object.md`.

## Process

1. Select the existing card or copy the template into the relevant cluster.
2. Locate the definition and follow its readers and writers. Record the reason for the boundary and what a specific change would touch.
3. Verify the source links and revision, then [regenerate the index](../CONTEXT.md#process).

## Outputs

One card per mapped object and a generated index per cluster. The clusters share this contract because they all describe the same kind of record.

## Check

A reviewer follows the definition and one direct caller from the card, then checks the stated boundary against the code.
