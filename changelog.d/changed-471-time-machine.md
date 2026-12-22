- On macOS, Time Machine no longer backs up workspaces or the install
  store ([#471](https://github.com/Spheroman/newgit/issues/471)). newgit
  marks the workspace root and `.newgit/installs/` excluded, as `tmutil
  addexclusion` would and as cargo does for `target/`, when it creates
  them or next touches an older one. Every workspace under the root is
  covered. Checkpoints live in the store under the project root, which is
  still backed up; work in a workspace that was never captured is not.
