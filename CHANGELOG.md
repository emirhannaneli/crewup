# Changelog

## 0.1.0 (2026-12-21)


### ⚠ BREAKING CHANGES

* project dir, config file, MCP server name and env var renamed.

### Features

* a custom shell_allow list implies workspace+shell ([f93c6b5](https://github.com/emirhannaneli/crewup/commit/f93c6b5c8e93985a5e431d03685f9e98849007c0))
* add crew --resume; fix tests writing to the real Codex config ([5ce9fbd](https://github.com/emirhannaneli/crewup/commit/5ce9fbd772bfb9dbfdc9334cc6d89d252d0a3aba))
* **config:** choose the crew and per-agent models in crewup.toml ([72f9b57](https://github.com/emirhannaneli/crewup/commit/72f9b57ee8cbf24fd19b08260a7d3a927772003e))
* crewdeck ilk sürüm (köprü, santral, adaptörler, TUI, init/doctor) ([931b8e9](https://github.com/emirhannaneli/crewup/commit/931b8e957d52e05c5786505c5f46b4dabbb4ad2c))
* delete old run logs on start (log_keep_days, default 14) ([83d5aae](https://github.com/emirhannaneli/crewup/commit/83d5aae73f7f0b7cc888c136eafa6dfb810f07ab))
* **doctor:** warn about Codex permissions and listed MCP servers; respect the crew ([52e4d15](https://github.com/emirhannaneli/crewup/commit/52e4d15b0dcab54291b2b9cd5a76e01f35a2876f))
* **doctor:** warn when shell_allow is set but permission is workspace ([ac2bcca](https://github.com/emirhannaneli/crewup/commit/ac2bccaf82c157289b2089aa85b45b86ddb0aad2))
* let agents use their own MCP servers and skills in crew runs ([e545df5](https://github.com/emirhannaneli/crewup/commit/e545df5a815ec7f7e200a0a3082c92f97db2301e))
* optional cost and token budgets per topic ([464e799](https://github.com/emirhannaneli/crewup/commit/464e7999ccb2db3fc04853b9eecd5fbd49f9e323))
* prompt-first TUI (home, job, question queue, job picker) ([d64efde](https://github.com/emirhannaneli/crewup/commit/d64efde00653cab8a86e409d393a36c5d33856f5))
* rename project to crewup, English-only, clickable TUI, auto-init ([7b471b9](https://github.com/emirhannaneli/crewup/commit/7b471b9fcf71066fe84f076315cc3fdad0ed83c9))
* resume without a topic opens the job picker; add --continue ([5c02f9b](https://github.com/emirhannaneli/crewup/commit/5c02f9b2a1987312e725a8919cfc9633ac470831))
* show why an agent is degraded; agy denials no longer degrade it ([9546282](https://github.com/emirhannaneli/crewup/commit/9546282500a180dedf3c81843f544e7a27da7035))
* skill and /mcp commands in the TUI; crew runs in a real background process ([ae1a0be](https://github.com/emirhannaneli/crewup/commit/ae1a0be8bd038e446c4b0d2dc73df0d8b7125c7a))
* track token use and cost per run and show it in the TUI ([90ff026](https://github.com/emirhannaneli/crewup/commit/90ff0261ff6e841075c0bb6664bfefd10178e261))
* **tui:** composer cursor with Claude Code style keys; Ctrl+O agent output replaces /live ([f3cea3b](https://github.com/emirhannaneli/crewup/commit/f3cea3be84638fc8a0364f423f9e30c8df7d930d))
* **tui:** Ctrl+T toggles mouse capture so text can be selected ([d15911f](https://github.com/emirhannaneli/crewup/commit/d15911f5c7f168ab45a1aa378c75870c6ada70b4))
* **tui:** drag to select and copy inside the app, like Claude Code (replaces Ctrl+T) ([6dfec0c](https://github.com/emirhannaneli/crewup/commit/6dfec0c96dd2ec8ebe78821bca5e1b4bb6528ec9))
* **tui:** slash command menu, markdown chat, working indicator, scroll and wrap fixes ([f8aab61](https://github.com/emirhannaneli/crewup/commit/f8aab6102eb410fd83f8f8c9d1c1c1888d469372))


### Bug Fixes

* **dispatch:** never wake agents whose CLI is not installed ([7d5b829](https://github.com/emirhannaneli/crewup/commit/7d5b8297ff437ee7020e57b591a9798f0a4e7874))
* **locks:** release an agent's locks when its run ends; normalize lock paths ([f7b2875](https://github.com/emirhannaneli/crewup/commit/f7b2875da1cf198d963e02d107fc4c33930ca1a8))
* pick a free bridge port per project so several projects can run crew side by side ([ce4a686](https://github.com/emirhannaneli/crewup/commit/ce4a6860b5a7dd45ed2091e4ed26db2bccc72a91))
* reap orphaned agents on macOS using ps instead of /proc ([c7d7ff4](https://github.com/emirhannaneli/crewup/commit/c7d7ff414338af58692015a7b4fd8a85b102609f))
* restarting crew lifts degraded agents ([1d1cc32](https://github.com/emirhannaneli/crewup/commit/1d1cc3267d1fc5696f5826a5ac20e5a3f7ee2ec8))
* **tui:** Ctrl+O shows live agy output (stream-json log) ([a2d20fe](https://github.com/emirhannaneli/crewup/commit/a2d20fed099ed323d129c726b7a920f255afba9c))
* **tui:** Ctrl+O shows live Claude output (stream-json log) ([4ae4841](https://github.com/emirhannaneli/crewup/commit/4ae4841cd25d39f6306ef930d9416f69422c9f99))


### Performance Improvements

* **dispatch:** wake on events instead of polling every 250 ms ([05dc44e](https://github.com/emirhannaneli/crewup/commit/05dc44e08c067e0beb5da886ef6e4c3832f82574))
