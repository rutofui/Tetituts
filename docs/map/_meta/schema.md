# System map card schema

Use lowercase kebab-case filenames. Each Markdown card starts with YAML frontmatter and one H1. Indexes take their title and status from the card.

| Field | Meaning |
| --- | --- |
| `type` | `object` for a type or module, `process` for an observed sequence |
| `universe` | `live` for a wired path, `leftover` for a superseded one still in use, `ghost` for an unwired reference |
| `status` | `stub` until filled, `verified` after source review, `stale` when the evidence needs another look |
| `verified_on`, `revision` | Review date in YYYY-MM-DD and Git commit or branch for a verified card |
| `cluster`, `entity` | Objects only. Parent directory name and repository-relative file defining the object |
| `consumes`, `produces` | Processes only. Inline lists of relative paths to the objects read and created or updated |

Link code to a file and line with a relative Markdown link and a `#L` anchor. Put the exact symbol in backticks inside the link label so [refresh.py](../_tools/refresh.py) can check it against that line. For descriptive labels, the script checks only the line range.

Keep direct effects on the card, with one plausible neighboring component outside the change. The [impact table](../effects/CONTEXT.md) only routes readers.

Verification applies to the cited code at the recorded revision. See the [capability matrix](../../matriks-kemampuan.md) for physical testing. Historical plans and local build output do not establish that a path is live.
