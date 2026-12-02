- A tracker in Git can declare the outside project it forks, `upstream =
  "github.com/pingdotgg/t3code"`, and merge it from inside newgit
  ([#489](https://github.com/Spheroman/newgit/issues/489)). Plain `newgit
  pull` merges it after the tracker's export targets, and `newgit pull
  <tracker> --upstream` merges it alone, leaving a conflicting merge in the
  workspace as `git merge` would: Git's markers under the mount, `git
  commit` to finish, `git merge --abort` to drop it.

  Before, a fork's upstream could only be merged outside newgit: clone the
  export target, merge there, push straight to it, then `newgit pull`. That
  was a second clone and a push that skipped newgit's review and merge.
  Upstream's commits are mapped through split as a rooted target's are, so
  the commit you make is a tracker merge whose second parent is upstream's
  tip, and the export pushes upstream's own ids back.
