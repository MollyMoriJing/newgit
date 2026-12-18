- A push cut off part way no longer blocks every merge after it.

  A stepped push stages its steps on scratch branches (`newgit-staging*`)
  and deletes them when it finishes. One that was cut off leaves them
  behind on the tracker's repo. The remote's merge checks fetched every
  branch of each tracker's repo, those included. Once t3code's repo held
  one partway into its upstream's history, every check failed (Artifacts
  answered HTTP 500), so no merge into `main` could land. The checks now
  fetch every branch except those.
