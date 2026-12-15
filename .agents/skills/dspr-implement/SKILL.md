---
name: dspr-implement
description: Implement a dspr feature, fix, or Linear ticket in this repository. Use when changing the Rust CLI, plugin hosting, measurements, reports, or accompanying documentation. Not for analyzing a user's plugin with dspr.
---

# Implement a dspr change

Ship one working behavior and its evidence. Keep explanations brief; explain Rust when it clarifies a decision, not as a separate lesson.

## Pick the change

- Follow the [project's Linear workflow](../../../docs/agents/issue-tracker.md). For a ticket, read its description, comments, status and native blockers. If asked to pick work, choose an unblocked issue in the dspr project. Confirm scope before starting ambiguous or blocked work.
- State the observable result and how you'll check it. Move a ticket to In Progress when starting implementation, not when only planning. Keep product decisions in the Linear overview and implementation details in the ticket; don't create a parallel repo spec.
- Inspect the checkout and available commands first. If the current ticket introduces a tool, test or docs surface, bootstrap only what's needed for that change. Don't assume later milestones exist.

## Implement and verify

1. Reproduce the bug or establish a known-answer example. Test through the interface a caller uses, then implement the smallest complete change. For DSP, state units, stimulus, measurement window and tolerance. Check a meaningful failure as well as success. Never widen expectations to get a pass.
2. Keep host dependencies and platform details in the adapter. Prefer synthetic buffers for portable tests and redistributable fixtures for native checks. Don't require a DAW, personal plugin collection or Node to build and test the Rust CLI.
3. Run focused checks, then the relevant project checks. For a Cargo project, check formatting, lint and tests using the repo's feature matrix. Run the actual changed command. For CLI changes verify help, readable output, JSON, diagnostics and exit status as applicable. Distinguish a skipped native check from a pass.

## Update the right documentation in the same change

| If you changed… | Update and check… |
|---|---|
| Commands, flags or defaults | Keep help in the CLI definitions. Regenerate the web reference, man pages and completions through the project's generators when available. Do not edit generated output by hand. |
| Suites, reports or errors | Update the versioned contract, schemas and examples together. Validate the examples and test consumers, including failure cases. |
| A measurement or user workflow | Update the relevant Starlight guide or recipe in `docs/site`. Show a runnable command, what to expect, how to interpret it and a pitfall. Use fixture-derived numbers and plots, not invented output. |
| How agents use dspr | Check the affected user-facing skills under `skills/` against the built CLI. Keep internal contributor skills under `.agents/skills/`. |
| An internal detail only | Update Rustdoc or contributor notes if a caller's assumptions changed. Don't create a public page for an invisible refactor. |

This repository is public. Never include private Linear links or internal IDs in repository files, commit messages or pull requests. Link to public docs or examples instead.

Keep the README high-level. Link to the relevant Starlight guide or runnable example; don't put expected readings or sample output in the README. Before the site exists, document verified readings and their interpretation in the runnable example. Once available, use the site's documented build and example checks when relevant. Do not present planned functionality as available.

## Finish

Review the diff against the acceptance criteria. Report the behavior, verification commands and results, docs affected, and any remaining gaps. For ticket work, record the outcome in Linear and move ready work to In Review, not Done. Leave incomplete work clearly identified. Don't commit, publish or release without the user's approval.
