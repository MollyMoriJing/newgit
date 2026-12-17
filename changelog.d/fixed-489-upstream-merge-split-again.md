- An upstream merge (`newgit pull <tracker> --upstream`) whose upstream
  side gets split again keeps the upstream's own tip as the merge's second
  parent ([#489](https://github.com/Spheroman/newgit/issues/489)).

  The side is split again when the commit it stands on gets another root
  commit, which is what happens when the remote settles it after a branch
  push. Split like any other commit, it became a new commit on the fork's
  line that held the upstream's whole tree. The merge then pinned that
  commit instead of the upstream's tip: history went sideways, and a large
  upstream made a push too big for the remote to take in one go (t3code's
  sync with pingdotgg/t3code was 110 MiB).
