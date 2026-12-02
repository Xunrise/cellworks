# ADR-0017: Remote projects are read through a helper binary, nothing is kept locally

## Status
Accepted

## Date
2026-12-02

## Context
Projects on a remote host were listed under their host but could not be opened: Cellworks identified them as
`host:path` and stopped there. Engineers keep code on Linux machines they reach over ssh and want the same map of it
without copying it to the laptop. The analysis (tree-sitter, the graph, the layout) lives in the app, and installing
the whole app on every host was never an option.

## Decision
We will read a remote project through a small helper, `cellworks-remote`, and analyse it locally and in memory.
- The helper is a std-only crate (`crates/remote-helper`) built as a static musl binary for Linux x86_64 and aarch64.
  It has three commands: `snapshot <path>` streams the files git shows (tracked plus untracked, not ignored; a plain
  folder is walked by the analysis's own rules) as `path\0len\0bytes` frames, `ls [path]` lists the visible
  subfolders and marks git repositories, and `--version` prints its version. The wire formats live in the helper's
  library, which Cellworks links, so both ends share one implementation.
- Cellworks installs the helper itself over ssh (`uname -sm`, copy the bundled binary, `mkdir -p`, write `.new`,
  `chmod`, `mv`, check `--version`) into `~/.local/bin/cellworks-remote`. It always runs it by that path, because a
  non-interactive ssh session does not have `~/.local/bin` on its PATH. The Linux helpers are cross-linked with
  `rust-lld` and bundled in the app.
- The snapshot is streamed into memory, mapped by the same code as a local project (behind a `ProjectFiles` trait)
  and dropped when the read ends. No project file is written to the local disk.
- A remote project is read-only: no editing, sessions, lens build or cells.
- The folder browser in the launcher lists a host's folders through `ls`. A folder that is opened is added to
  `[hosts."<name>"] projects` in `settings.toml`, which the app now writes for this key as well (ADR-0015).
- Authentication stays the user's ssh configuration (`BatchMode=yes`); Cellworks handles no credentials. Every path is
  single-quoted for the remote shell and host names pass the existing guard.

## Consequences

### Positive
- The remote machine needs only ssh, git and one small file; nothing of the project reaches the laptop's disk.
- The analysis is the local one, so a remote project looks like a local one.

### Negative
- The whole tree of a project is held in memory for the length of a read (files over 2 MiB are left out).
- Git history is not read on the host yet: the co-change lens and per-line history are empty for a remote project.
- Domain documents (`docs/domain`, arc42) are not read from the host yet.
- A remote project is read once per open; there is no refresh or watch.
- The helper has a version that must match the app's; an older one is reported and reinstalled from the app.

### Rejected
- Copying or caching the project locally (ssh plus tar, sshfs): the code is meant to stay on the host.
- Installing the full app on the host: too heavy, and the analysis does not need to run there.
- Running the analysis remotely: the map is built locally; the helper only ships bytes.
