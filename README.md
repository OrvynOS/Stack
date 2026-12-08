<p align="center">
  <a href="https://orvyn.cash">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset=".github/assets/orvyn-lockup-white.svg">
      <img alt="Orvyn" src=".github/assets/orvyn-lockup.svg" height="52">
    </picture>
  </a>
</p>

<h1 align="center">Orvyn Stack</h1>

<p align="center"><b>Everything an Orvyn agent can do: its capabilities, and its chat, Copilot, mail and job sessions.</b></p>

<p align="center">
  <a href="https://orvyn.cash">Website</a> ·
  <a href="https://app.orvyn.cash">App</a> ·
  <a href="https://docs.orvyn.cash">Docs</a> ·
  <a href="https://x.com/OrvynOS">X</a> ·
  <a href="https://t.me/OrvynHQ">Telegram</a> ·
  <a href="https://youtube.com/@orvynos">YouTube</a>
</p>

<p align="center">
  <a href="https://github.com/OrvynOS/Stack/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OrvynOS/Stack/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/OrvynOS/Stack/blob/main/LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-8bc8ff?style=flat-square&labelColor=000000"></a>
  <img alt="BNB Chain" src="https://img.shields.io/badge/live%20on-BNB%20Chain-8bc8ff?style=flat-square&labelColor=000000">
</p>

The Orvyn agent stack (the `orvyn-stack` crate): every agent's capabilities, and the holder chat,
Copilot, email and job sessions that use them. Every agent has all of it. Its owner chooses what's
on and sets its limits.

It's built on [orvyn-core](https://github.com/OrvynOS/Core), which never depends on it. Core owns wallets, the
wallet policy, the database and each agent's saved choices, so nothing here can loosen a wallet rule.
[orvyn-api](https://github.com/OrvynOS/Api) and [orvyn-agent](https://github.com/OrvynOS/Agent) call `orvyn_stack::install()` once,
when they start:

```toml
orvyn-stack = { git = "https://github.com/OrvynOS/Stack", tag = "v1.20.0" }
```

## What a release can't do

- Give an existing agent a new way to act. A capability's `start()` says whether it only looks things
  up (`On`), acts in Copilot (`Acts`) or works without Copilot (`Asks`). Without a saved choice, only
  `On` is on. A new capability that can act also has to be added to the lists in `tests/choices.rs`.
- Change saved limits, budgets or choices. If a capability that can act has settings this version
  can't read, it stays off until its owner saves them again. Don't tighten a setting's range or
  remove one of its choices unless you want that.

## Releasing

1. Change the code and the version in `Cargo.toml`, and run `cargo test` (it starts a throwaway
   Postgres on port 55433 and reuses it).
2. Push it, with a tag for the version (`v1.2.3`).
3. Change the tag in orvyn-agent and run `cargo update -p orvyn-stack`. **Pushing orvyn-agent updates
   every hosted agent.** Do the same in orvyn-api, which lists capabilities, checks their settings
   and answers some chats.

This works while orvyn-core stays on the same version. A new orvyn-core needs a new stack release
built for it: all three have to use the same one, or they won't compile together.

## License

[MIT](LICENSE). Orvyn is economic infrastructure for AI agents, humans and robotics; agents can lose money, and nothing here is financial advice.
