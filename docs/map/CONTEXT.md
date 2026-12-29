# Using and maintaining the system map

This map covers the main paths inside the Tetituts repository. Start at the [catalog](AGENTS.md), open one card and check the linked implementation. A card records what was inspected at its revision. Code and [contracts](../kontrak/README.md) take precedence.

## Inputs

- Working set comes from the affected row in `effects/CONTEXT.md` and the source and test links it leads to.
- Reference files are `_meta/schema.md` and the contract for the shelf being edited, `objects/CONTEXT.md` or `processes/CONTEXT.md`.

## Process

1. Verify the [objects](objects/CONTEXT.md) first, then trace the [process](processes/CONTEXT.md) and update [change impact](effects/CONTEXT.md). Limit each read to the relevant symbols and callers.
2. From the repository root, run the [refresh script](_tools/refresh.py) with Python 3.10 or later. It calls the [local skill](../../.agents/skills/icm-architect/SKILL.md) to rebuild indexes and check map links, then checks line numbers and named symbols on verified cards.
3. When editing repository guides or contracts, run the second command to include their links and input paths.

```sh
python -I docs/map/_tools/refresh.py
python -I .agents/skills/icm-architect/scripts/links.py . --skip target --skip work
```

## Outputs

Keep the changed cards, generated `_index.md` files and impact links together. The [ICM Architect source](https://github.com/RinDig/icm-architect/tree/8bc2f5610d3843b3ffa31a142effe6b6337fef3c) and [license](../../.agents/skills/icm-architect/LICENSE) identify the bundled version.

## Check

A reviewer starts at [the repository guide](../../AGENTS.md) with a concrete edit, follows a row to a card and verifies the cited behavior, one affected caller, one unaffected neighbor and one test. If the source has moved, recheck the claim before updating the citation or mark the card stale.
