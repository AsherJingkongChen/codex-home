# codex-home

> Codex's home.

**Features:** Codex hooks (one binary per event).

**Status:** being rebuilt from [claude-home](https://github.com/AsherJingkongChen/claude-home); until it is, the hooks still speak Claude Code.

## Install

```bash
cargo install --locked --path . --root ~/.codex/hooks
```

Plus, copy `"hooks"` from `.codex/hooks.json` into `~/.codex/hooks.json`, then trust them in Codex's `/hooks`.

## Uninstall

```bash
cargo uninstall --root ~/.codex/hooks codex-home
rm -r ~/.codex/sessions/*/*/*/transcript/latest/
```

Also, remove those `"hooks"` entries from `~/.codex/hooks.json`.

