- `newgit serve` lands a merge, and a mirror's pull, with about a third
  fewer Git processes and far fewer flushes of the disk: on the dogfood
  project, the server's part of a merge went from 59–60 Git processes to
  38.

  A landing waited mostly on processes starting (5 to 8 ms each on a
  loaded Mac), not on Git. The landing log is now written in process, its
  objects synced with one flush of the device, then its `main` moved by
  one compare-and-swap. Before, `git fast-import` unpacked each entry's
  few objects with a full flush each. A merge's pins are read through
  its readers, not one `ls-tree` a tracker. Each repository is read
  through one `git cat-file --batch-command` instead of a `--batch` and a
  `--batch-check`. A mirror's pull places its commits in process and
  shares its readers with the merge it lands. A commit copied into its
  store gets no landing ref there (but in a widening, whose move copies
  the tracker's refs on and needs the commit among them): nothing
  collects the store while the
  merge holds its root, `git gc` keeps what any recent object reaches, and
  every later placement copies again what the store lacks. A mirror's
  pull checks a commit it copied into a landing whole, and brings the pack
  when part of its history was collected. The two `objects` uploads of a
  merge no longer queue on the server's database lock. A finish's readers
  serve its attempts only while every tracker is in the store it was in.
  What is durable when is unchanged:
  objects before the log's commit, the log before the stores' refs, refs
  before rows, rows before the answer. `NEWGIT_TRACE=1` on the server says
  where each request's time went.
