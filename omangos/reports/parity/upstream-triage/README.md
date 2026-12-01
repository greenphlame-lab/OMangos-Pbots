# Upstream triage — the 94 commits `UPSTREAM_TRIAGE.md` had not read

One file per subsystem, produced 2026-08-05 by a read-only triage fleet over
`4d42ae0b..ead2f062b` (oracle HEAD). Every commit was classified from its **diff**, not its subject
line — several subjects actively misdescribe the change, and at least three commits were shown inert
only by measuring live row counts.

`todo-*.txt` are the input lists (short SHA + subject), kept so a re-run can be diffed against this
pass rather than started over.

## Coverage

| File | Area | Read |
|---|---|---|
| `Entities.md` | `src/game/Entities` | 33 of 33 |
| `Spells.md` | `src/game/Spells` | 27 of 27 |
| `AI.md` | `src/game/AI` | 19 of 19 |
| `sql.md` | `sql/` | 19 of 19 |
| `Maps-Chat-BG.md` | `src/game/{Maps,Chat,BattleGround}` | 24 of 24 (23 distinct) |
| `Globals-Motion.md` | `src/game/{Globals,MotionGenerators}` | 16 of 16 |

## The section that matters

Each report carries a **"Port may share the bug"** section. That is the point of the exercise: an
upstream commit is only interesting here if this port has the defect it fixes. Confirmed and still
open at the time of writing:

- **Mono skills reload as `1/1`**, discarding `SKILL_FLAG_MAXIMIZED` — character *create* grants
  `5/5` and *login* normalises it back, so the two disagree today (`Entities.md`).
- **EAI `FRIENDLY_MISSING_BUFF` modes 0 and 2 are inverted** across all 34 live event-16 rows — and
  the port's own doc comment and test pin the wrong semantics, so nothing fails loudly (`AI.md`).
- **No model-restore ladder**: a transform ending on a shapeshifted druid snaps to the humanoid
  model (`Spells.md`, 219 spells carry the aura).
- **WSG flag-carrier HUD indexed by flag owner instead of carrier**, inverted in three places, plus
  `FlagDropped` broadcasting no world state at all (`Maps-Chat-BG.md`).
- **AV map-completion honor** — the port replicated a *suspected* upstream bug knowingly; upstream
  has since confirmed and fixed it (`Maps-Chat-BG.md`).
  Resolution: ported in d5a4eec1; the payout is kill-based honor and the bug is no longer
  replicated.
- **Vendor list has no dedup** — 4 live NPCs show duplicated items (`Globals-Motion.md`).

## Already actioned from this pass

- The **CLS damage rework** (`101a87e2a`), found independently by three of the six reports: creature
  swings were ~30% high because the port read post-rework columns with the pre-rework formula. Fixed
  in `3fe51dec`; the reference's own rework is defective and is filed as `UPSTREAM_BUGS.md` U7.
- `90f155e1c` was **removed** from `UPSTREAM_TRIAGE.md`'s PORT list — `137de11cb` reverted it in
  classic and the port already matches.

## Reading these critically

Every report states what it did *not* verify. Where a claim rests on reading source rather than
running it, it says so. Two specifically flagged their arithmetic as unobserved — that arithmetic
turned out to be right, but the flag was correct to raise. Treat a "port shares the bug" line as a
lead to verify, not a finding to action blind: this campaign has repeatedly found that a report's
suggested fix is wrong about as often as its premise.
