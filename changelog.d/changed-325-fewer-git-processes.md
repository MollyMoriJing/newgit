- `spawn`, `git push`, `spawn --from-checkpoint` and `merge` start far
  fewer Git processes
  ([#325](https://github.com/Spheroman/newgit/issues/325)).

  On macOS a process start is most of what a small Git command costs, and
  these asked Git the same questions over and over. Now: the `shallow` file
  is read, not asked about before and after every fetch; Git's
  auto-maintenance runs once per repo as a command ends, instead of after
  each of a push's dozen fetches; the outgoing check (files a tracker
  outside Git owns, paths held encrypted) is one walk where it was two, and
  a walk that passes is recorded by commit id, so the next push judges only
  new commits instead of the whole history again (nothing is skipped that
  no walk under the same rules judged); a sync splits the instance's head
  once, not twice; and repeated ref, fork-record, pin, remote-URL and
  workspace-config reads are made once per command. On the newgit project
  that took a warm push from ~470 Git processes to ~290 and a merge from
  ~370 to ~260.
