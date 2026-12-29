# Processes across components

## Inputs

- Working inputs are the relevant object cards from `../AGENTS.md`, their source links and one test exercising the action.
- Reference files are `../_meta/schema.md` and `../_templates/process.md`.

## Process

1. Choose a path that runs in the current tree. Copy the template for a new process.
2. Trace the initiating action through the actual calls to the visible or saved result. Include a failure or recovery branch that explains the design.
3. Link the input and output objects, then [regenerate the index](../CONTEXT.md#process).

## Outputs

Each process has a card alongside the [generated index](_index.md).

## Check

A reviewer traces the numbered calls from the trigger to the observed result and confirms the linked test covers that path.
