- A push of a large history no longer fails part way with `Invalid or
  expired token`.

  A large push goes in steps, and sending one can take longer than a
  newgit.dev credential lasts: fifteen minutes for a checkpoint's push to an
  instance's fork, ten for a merge's push. t3code's sync with
  pingdotgg/t3code took longer than either, so every attempt failed part
  way and started over from the beginning. A checkpoint's push now asks for
  a new credential before any step that would start within five minutes of
  the current one expiring. A merge's write passwords, which nothing can
  renew part way, now last an hour. That is still within the time
  newgit.dev remembers the merge, and they are revoked when it lands.
