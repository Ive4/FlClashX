# Branches and Worktrees

## Start Work

1. Check `git status --short --branch`, `git remote -v`, and `git worktree list`. Fetch `origin` before choosing a base.
   FlClashX integrates into `origin/main` at `Ive4/FlClashX`. Use `upstream` to inspect or backport specific changes
   from `chen08209/FlClash`.
2. Reuse the current branch or worktree when it already belongs to the task. Create a branch only for work that needs
   isolation, a pull request, or an explicitly requested branch. Base it on current `origin/main` unless the task
   depends on unpublished commits. Keep one branch per task and name it `<type>/<short-topic>`, for example
   `fix/windows-access`. Use a detached worktree for temporary validation that needs no published branch.
3. Run builds and tests from the intended commit. Prefer an existing manual CI workflow on that ref. If CI needs a
   temporary branch, record the task it serves and remove it when verification and integration finish.

## Integrate and Clean Up

1. Fetch `origin` and inspect the commits and changes unique to the branch. Resolve conflicts against the supported
   implementation and verify the resulting behavior. Report any branch changes that are superseded or still pending.
2. Verify the intended change in `origin/main` before deleting a remote task branch. For a regular merge, use
   `git merge-base --is-ancestor <branch-tip> origin/main`. For a squash merge, check the merged pull request and
   confirm the resulting changes on `origin/main`. Check for open pull requests, running builds, and local branches
   that still track the remote branch. Keep a branch while another active task depends on it.
3. Check `git status` in each affected worktree, including untracked files. Preserve unique commits and any staged,
   unstaged, or untracked work before removal. Keep a recoverable ref or bundle for archived work and record its
   location and commit. Use `git worktree remove` and `git branch -d` for clean, integrated local work. Use the
   task's existing authorization for remote updates and branch deletion. Force pushes and removal of unmerged user
   work require explicit authorization.
4. Re-fetch, check the remaining branches and worktrees, and report the final `main` commit and any refs still in use.

`tool/worktrees.sh list` shows each worktree's owner and uncommitted status. Use it to identify candidates before
running `tool/worktrees.sh prune`, which removes clean worktrees in bulk. `.claude/worktrees/` is ignored by Git.
