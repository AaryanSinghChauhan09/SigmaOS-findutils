# SigmaOS-findutils

File search and argument batching: find, xargs, locate

**Status:** Implemented · stability `beta` · rust · GPL-3.0-or-later

## Component Contract

- **Provides:** `sigmaos-find`, `sigmaos-locate`, `sigmaos-updatedb`, `sigmaos-xargs`
- **Depends on:** none declared
- **Test evidence:** `cargo test`
- **Next milestone:** runtime integration

## Overview

File discovery and argument-batching tools for SigmaOS — four small
binaries in one crate covering `find`, `xargs`, `locate`, and
`updatedb`.

- **Category:** Base / POSIX tools
- **Language:** Rust

## Binaries

| Binary | Purpose |
|---|---|
| `sigmaos-find` | `find`-style traversal with predicates |
| `sigmaos-xargs` | batch stdin lines into argv |
| `sigmaos-locate` | query the locate database |
| `sigmaos-updatedb` | rebuild the locate database |

## CLI

```
sigmaos-find <path>... [predicate...]
  predicates: -name P  -iname P  -type f|d|l  -size [+|-]N
              -mtime [+|-]N  -empty  -not P  -a

sigmaos-xargs [options] <cmd> [args...]
  options: -n N (max args, default 128)  -0 (NUL input)  -I{{}} replace

sigmaos-locate <needle>
sigmaos-updatedb <path>...
```

The locate database lives at `$SIGMAOS_LOCATE_DB` or
`~/.local/state/sigmaos/locate.db`.

## Build & Test

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

Part of the SigmaOS multi-repository component ecosystem.

## What's next

- Declared next milestone: runtime integration
- Harden edge cases, extend differential tests against the reference behavior, and wire the component into the ISO image / dependent suites.
- Agent entry points: `AGENTS.md` (rules), `STATUS.md` (current state + fleet connections), `COMPONENT.toml` (contract), `wiki/` (full docs).

## See Also

- [SigmaOS](https://github.com/AaryanSinghChauhan09/SigmaOS) — fleet connector & registry
- [SigmaOS-coreutils](https://github.com/AaryanSinghChauhan09/SigmaOS-coreutils) — Core utilities suite dispatcher for SigmaOS — busybox-style multicall resolving sigmaos-<applet> binaries on PATH
- [SigmaOS-ISO](https://github.com/AaryanSinghChauhan09/SigmaOS-ISO) — bootable images + installers

## Links

- [Repository](https://github.com/AaryanSinghChauhan09/SigmaOS-findutils)
- [README](../README.md) · [AGENTS](../AGENTS.md) · [COMPONENT.toml](../COMPONENT.toml)
- [SigmaOS Fleet Registry](https://github.com/AaryanSinghChauhan09/SigmaOS)
- [SigmaOS Documentation](https://github.com/AaryanSinghChauhan09/SigmaOS/wiki)
