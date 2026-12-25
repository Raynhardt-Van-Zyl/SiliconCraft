# ADR 0008: Merging the designs of two branches

- Status: accepted
- Date: 2026-12-24
- Spec: DESIGN_SPEC.md §12.3 (native project format), §6 (DB-002, DB-005, DB-009)
- Code: `crates/database/src/merge.rs`, `crates/engine/src/merging.rs` and `apps/cli/src/merge.rs`

## The problem

An identifier comes from the counter of its design (ADR 0001), so two branches give the same ones to different
objects. Git merges the files as text. Issue #132 has the two results: a merge that Git calls clean gives a
project that no command opens, or `design.json` has conflict marks. Without this record's changes a third result
is worse, because nothing tells the person: Git joins two versions of one rectangle. From -20 to 10 on one branch
and from 0 to 90 on the other becomes from -20 to 90, which nobody drew, and the project opens.

## Decision

`siliconcraft-cli merge` combines the designs of two branches. It reads three versions of the project from
folders that the person makes with Git: the last common one (base), the one of the branch that the person is on
(ours) and the one that is merged into it (theirs). It writes the result to the project folder, and there only
the design files. What was there before is kept in a folder beside them. It never runs Git. Messages about a
design that a Git merge can have broken name the command, and so does the README. The files keep schema 1, and
version 0.1.0 opens a merged project.

### What is the same object

A library, a cell or a view is the same in all versions if the names are the same: that of the library, of the
cell and the kind of the view. They are compared exactly, and nothing renames them. An identifier never decides
this. It could seem to work at the first merge of a branch, but after that ours has other identifiers for the
objects that came from theirs, and theirs goes on with its own.

Two views have the same contents if their nets, ports, instances and shapes are the same by position, in the order
of their identifiers. A net is compared by its name, a placed cell by its names, and everything else exactly. The
order counts, because the order of the ports is that of the nodes in a netlist. The order between two kinds of
object does not.

### Which version the result has

- **A view** is that of the side that changed it since base, whole. If both have the same contents, there is
  nothing to decide. If both changed it in different ways, the merge stops. The person can take the version of one
  side with `--take-ours` or `--take-theirs`, and draws the other change again.
- **A cell** that one side removed is gone, if the other side has the views of base. Otherwise the merge stops.
  A cell that is new on both sides is one cell with the views of both.
- **A library** follows the same rule with its cells. Its flag for reading only is that of the side that changed it.
- **The merge also stops** if a view of the result places a cell that one side removed, and if cells would contain
  each other. Those have no choice, because no version of one file solves them. The person removes the placement in
  one of the copies with the usual commands and runs the merge again. The project folder still has the file as Git
  left it, which is then in none of the versions, so that run needs `--replace`.

All conflicts are reported together, each with its files. Only loops are looked for after everything else is
solved. While there is a conflict, nothing is written.

The first use of a PDK device makes a library, a cell and a symbol. If that happens on both sides, it is one
library with one cell afterwards, because the names are the same.

### Identifiers

Every library, cell and view that ours has keeps its identifier, and so does everything in a view that is as in
ours. New identifiers start at the higher one of the two counters and go up in the order that theirs has. The
revision is one above the higher one of the two.

If a view comes from theirs and ours has left it as in base, its objects are followed through base: the object
at one position in base has the identifier at the same position in ours. Theirs keeps those up to the first
object that base does not have. From there on, all objects of the same kind get new ones. An undo can bring back
an object with an identifier in the middle, and this rule keeps the order. For ports 10 and 25 in base and
ours, and 10, 20 and 25 in theirs, 10 stays and the other two are new.

The report lists the new identifiers, because scripts of theirs can have the old ones.

Amended on 2026-12-25 by [ADR 0010](0010-layout-of-an-instance.md): a layout can record for which instance of the
schematic a cell was placed, by its identifier. The layout and the schematic of the result can come from different
sides. So such a record is kept, with the new identifier, only if the versions show that it is the same instance, and
it is dropped and listed otherwise. For whether two views have the same contents it only counts whether there is a
record.

### Technology

The technology lock follows the rule for a view, and having none is a value too. Two different changes are
refused. The command does not write the lock: if the one in the project folder is not that of the result, it says
which file to copy.

If only one branch has added a package, the design of the other one was never compared with it. It can use
layers that the package lacks, or a cell with the name of a device, and `add-package` would refuse it. So the
merge asks for that command in the copy of the other branch first, unless that branch has not changed the
design. After that both sides have the same lock. A design that does not fit is refused there, where the person
can still change it.

### What the project folder had before

Before the first design file changes, the command copies all design files, the manifest and the lock to a new
folder `before-merge-<number>` in the project, byte by byte. This is not only for the cases that it can see.
Whether a project folder has later work, and whether the three folders belong to this Git merge, can't always be
told from the files. Every rule for that so far had a case that it missed, and then work was gone without a
message. With the copy, a wrong answer costs a look into a folder.

- **It has all design files and not only the replaced ones.** So it is a project that every command opens, if
  the one before did. Going back is one rule: remove the design files and copy those of the folder to their
  places.
- **It is in the project,** because that is on the same disk, can be written to and is covered by the lock of
  the project. It has its own `.gitignore`, so `git add` of the project does not take it, and Git does not list
  it.
- **It is whole or not there.** It is written and flushed under a name that is reserved for saving, and renamed.
  Only then the save begins. If the disk is full, nothing has changed. If the save is cut off after its commit,
  the folder is there and the next command that opens the project finishes the save. If it fails there, the
  message names the folder. If it is cut off before, the folder can stay, and the next run makes another one.
- **It has what the save replaces.** A design file that changes between the copy and the save stops the save.
- **No command removes or replaces it.** A second merge makes the next number. The person removes the folders.

Files that are no design files stay where they are. The copy leaves out files with a name that is reserved for
saving (ADR 0002), because they belong to a save that was not finished.

### What the report says to check

The result is checked as every design is when it is loaded. No electrical or design rule is checked. So the
report lists each cell that neither side had like this, with all that it places and with the technology of the
result. It also names the schematics with a symbol that comes from the other version. The rules cannot find two
pins that changed places there.

### What is refused before a merge

- Two of the four folders are one, or the projects have different names. A branch can have renamed the project, so the
  message says what to do then.
- A folder is no project, its design does not open, or it has another schema.
- Two of the designs are equal. Then Git's result is right, or a folder is the wrong one.
- A side is not at a higher revision than base, or its counter is lower. Then two folders are exchanged, or that
  branch took the project back with Git. For the second case the message says what to raise.
- Something in the project folder is in none of the versions. That is later work, a mixture that Git made, or
  the three folders are those of an earlier merge. In a project without the attributes below, a mixture is
  common when a branch is merged again, because Git then joins views that have other identifiers in ours.
- The folder is at a revision above that of base, and it is not the one of ours or of theirs, where Git leaves
  it. So somebody has saved since. This includes an earlier run of the command with other choices.

The last two hold also if the design does not open. Files with conflict marks cannot be compared, but a
`design.json` with them has the revisions of both sides, and the higher one counts. With `--replace` the merge
goes on all the same, and the report repeats what is not in the result: up to 20 things and how many more there
are. One of them can be a mixture that Git made and the next one somebody's work. The other refusals have no such
option.

These two rules find what is certain and no more. A person can overlook a conflict, save until the project is at
the revision of theirs, and put each view back to how a version has it. The command then takes the folder for
what Git has left, and the work is only in the copy. If Git has kept the files of ours everywhere, the folder is
as after the earlier merge, and nothing in it shows that the three folders are old. So the help says to remove
them first. If the project has the result already, the command does not say that it has merged anything, but
what to do if Git has merged since.

### Help from Git and from messages

A new project has a `.gitattributes` with `-merge` for the design files. Git then takes such a file whole from one
branch, and reports a conflict if both changed it. SiliconCraft never reads this file and never writes it again.
It does not replace the command: branches that each changed another cell still give one identifier to two objects.

A message about files that do not fit together says that a Git merge can be the cause. A design file with conflict
marks is refused with a message that names the command, and one identifier that is used twice is reported with
both objects.

## Examples

Base has the counter 12 at revision 11, written 12/11: library 1 with cells ONE = 2 (layout 3, shape 4), TWO = 5
(layout 6, shape 7) and TOP = 8 (layout 9 with instance 10 of ONE and 11 of TWO).

| Ours | Theirs | Result |
| --- | --- | --- |
| Label 12 in ONE, 13/12 | Label 12 in TWO, 13/12 | Label 12 in ONE and 13 in TWO, 14/13. TOP is to be checked again |
| Label 12 in ONE, 13/12 | Labels 12 and 13 in TWO, 14/13 | The labels in TWO are 14 and 15, 16/14 |
| Cell BUF = 12 with layout 13 and shape 14, 15/14 | Cell INV = 12 with layout 13 and shape 14, instance 15 of it in TWO, 16/15 | BUF stays. INV = 16, layout 17, shape 18, instance 19 of cell 16, 20/16 |
| The result above, with theirs of the row above as base | Another instance of INV = 12 in TWO, with identifier 16, 17/16 | It is instance 20 of cell 16, and the first one stays 19, 21/17 |
| Shape 4 moved | Shape 4 removed, or any other change in ONE | Conflict about the layout of ONE |
| Layout of ONE changed | Schematic of ONE added | Both. ONE and TOP are to be checked again |
| BUF went away by going back with Git | BUF placed in TOP | Conflict, also if ours has given the identifier of BUF to another cell |
| TWO placed in ONE | ONE placed in TWO | Conflict with both placements |

## Alternatives

- **Only documentation and a better message.** The person would have to draw one side's work again, although in most
  merges both sides changed different views.
- **Identifiers that two branches cannot both choose**, such as random ones or one range for each branch. The order
  of the identifiers has a meaning: ports follow it in a netlist, and saved files are in that order. Random ones
  would give another order on every run, so the same edits would no longer give the same bytes (DB-009). Ranges
  need somebody who hands them out. Both change what the files of schema 1 mean, and Git would still join two
  drawings into one.
- **Joining the changes in one view** object by object. Two edits that are each right can be a short, an open or a
  broken rule together, and a merge that reports success would hide that. A later version can add this for changes
  that are far apart.
- **Following objects by identifier.** The second merge of a branch would mix up objects, as described above.
- **A merge driver or a merge tool of Git.** Git calls these for one file at a time, and the identifiers of all files
  depend on each other. Each person would also have to set it up in the configuration of each clone.
- **Repairing the folder that Git has merged.** The folder does not say which of two objects with one identifier a
  reference means, and it does not show that Git joined two drawings.
- **Writing the result to a new folder.** The person would have to move it into the repository, and every step
  of that can lose what this record wants to keep.
- **Keeping only the files that are replaced.** It needs less room, but such a folder does not open, and going
  back needs a list of the files that the merge has added.
- **Reading the files of `.git`** to see whether the three folders are the parents of this merge. That can work
  while a merge is stopped, because its parents are in small text files. The parents of a finished merge are in
  a compressed object, and the copies need not be made by `git worktree`. A check that is silent in the most
  common case would be trusted and is not worth its code.
- **Running Git from the command.** The person would see less of what happens in the repository, and Git would become
  a requirement of the program and its tests.

## Consequences and open points

- Two people can work on different views of one project and get a project that opens. They should agree on who changes
  which view.
- The person runs three Git commands before the merge and five after it, and a merge that Git calls clean needs
  the command too. The help of the command has them as lines to paste.
- Each merge that changes something needs room and time for one more copy of the project, until the person
  removes it.
- No command removes or brings back a library, a cell or a view. If one branch took one back with Git and the other one
  changed or placed it, the way on is to undo that on a branch, as with `git revert`, and to merge again.
- An identifier of theirs can change at a merge. A script, a testbench or a saved net name that has one keeps its
  meaning only along ours.
- A view keeps its file name if ours has it. A view that is new from theirs can get another one.
- Undo and the audit log are not saved with a project, so there is nothing of them to merge. Only Git takes back a
  merge. A session that had the project open cannot save over the result.
- The three versions, the design of the project folder and the result are in memory together. The time grows with their
  size and not with the depth of the hierarchy.
- Two unrelated cells with one name become one cell if their views are of different kinds. The report lists them.
- With two last common commits the person has to choose one as the base. An older base gives more conflicts. And if
  one branch has taken a view back to how it was in that base, the result has the view of the other branch. The list of
  changes shows it.
- The help does not cover a rebase, a cherry-pick or a merge of more than two branches at once. Neither the MCP server
  nor the desktop app has the command. They show the messages that name it.
