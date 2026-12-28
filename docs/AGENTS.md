# Maintaining `docs/`

## What goes where

| Path                         | Holds                                                             | How it changes                            |
| ---------------------------- | ----------------------------------------------------------------- | ----------------------------------------- |
| `design.md`                  | How Slacker is designed now, and open questions                   | Rewritten in place; no history            |
| `specs/ui/<view>.md`         | Per-view UI intent and CNL contract (from `specs/ui_template.md`) | Updated in place as the view evolves      |
| `decisions/NNNN-slug.md`     | One choice and why it was made                                    | New file per choice                       |
| `findings/topic.md`          | Measured behavior of OS and other apps                            | Updated in place, with dates and versions |
| `history/YYYY-MM-DD-slug.md` | Point-in-time snapshots                                           | Body never rewritten                      |

## Decisions

Take the next free number and never reuse one. Each file starts like this:

```markdown
# NNNN: Title that states the choice

- **Date:** YYYY-MM-DD
- **Amends:** [0001](0001-slug.md): which part, in a few words
- **Related:** [design.md](../design.md), [finding](../findings/topic.md)
```

Then `## Context`, `## Decision` and `## Consequences`. List rejected alternatives under Context. Leave out link lines that would be empty.

Once a decision is committed, don't change what it says. Edit only its link lines, broken links and wording that leaves the meaning intact. To change or drop the choice, or to settle something it left open, write a new decision.

A decision is in force unless it has a `Superseded by` line.

### Check earlier decisions when drafting

Do this for every new draft.

1. Read every file in `decisions/` in full, including superseded ones. Also read `design.md` and `findings/`.
2. Compare the draft with each decision's choice, its consequences and its rejected alternatives.
3. Classify every overlap:

| Result     | Test                                     | Record in the new file    | Record in the old file        |
| ---------- | ---------------------------------------- | ------------------------- | ----------------------------- |
| Supersedes | The whole old choice is replaced         | `Supersedes`              | `Superseded by`               |
| Amends     | Part of it changes; the rest stands      | `Amends`, naming the part | `Amended by`, naming the part |
| Depends on | The draft only holds if the old one does | `Depends on`              | `Required by`                 |
| Related    | Same subject, no conflict                | `Related`                 | `Related`                     |

4. If the draft picks something an earlier decision rejected, say in Context what has changed.
5. If the draft conflicts with a decision in force or a finding, tell the user before going further. Quote both sides and ask whether to change the draft, amend or supersede the old decision, or check the finding again. Don't pick for them.
6. Report the result with the draft: which files you checked and what each overlap is, or that there are none.

### After the check

1. Follow the `Required by` links of each superseded or amended decision, and check that each still holds.
2. Update `design.md` to match, including its open questions, and link the decision from the changed section.

## Findings and history

- Give each finding the date and the OS and app versions it was measured on.
- When a new measurement contradicts a finding, update the finding, then check every decision it links to. Tell the user about any that no longer holds.
- History files may gain links and a note at the top saying what was superseded and where to look now.

## Two-way links

If one file in `docs/` links to another, the second links back.

- Use relative Markdown links, not paths in backticks.
- Decisions keep return links in their header. Other files keep them in a `## Related` section at the end. An inline link elsewhere in the text still needs its return link there.
- Add both ends in the same change.
- When you rename, move or delete a file, update every file that links to it.
- Name Beads issues by ID, such as `slacker-0h5`, and add a note on the issue pointing back to the document.
- `specs/ui_template.md` is a template and needs no live return links.

Links from code, the root `AGENTS.md` or external sites need no return link.

## Before handing back

- Every changed link resolves and has its return link.
- Both sides of each relation agree.
- `design.md` says nothing that contradicts a decision in force.
- Specs in `docs/specs/` state target intent only — no inline progress, status, or migration annotations (`(planned)`, `(deferred)`, `(not yet ...)`, `"when implementing"`).
