- A push, a merge, `spawn` and `spawn --from-checkpoint` ask Git each
  question once
  ([#325](https://github.com/Spheroman/newgit/issues/325)).

  They started a Git process for every small question, often the same one
  again a few steps later: what a ref names, whether an object is there, a
  merge base, a listing or a config value. On macOS the process start is
  most of what each costs. Now each repository has one long-lived
  `git cat-file` that resolves names and reads objects as they are on disk
  when asked; an object read is kept for the rest of the command; a merge
  base answers ancestry both ways round; and a listing or config read
  repeated with no write in between gets the answer Git already gave. Every
  Git newgit starts that is not a read counts as a write and makes those
  answers old, as do a resource's hooks and taking a lock another process
  also takes. A deleted object never reads as there, whoever deleted it:
  each `cat-file` watches its repository's packs and starts again once one
  it could have open is gone, and an object read while loose is looked for
  again. A command that leaves a resource's server running asks Git
  directly from then on. `newgit serve`, the long-running commands and the
  `endpoint-*` steps are unchanged. On the newgit project a warm push starts
  ~60 fewer Git processes and reads about a quarter as many objects out of
  Git.
