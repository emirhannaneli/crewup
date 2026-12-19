# crewup

crewup lets Claude Code, Codex and Antigravity sessions working on the same project exchange messages and divide up tasks locally. A single Rust binary includes the MCP bridge, dispatcher and terminal UI. Run it with `crew` or `crewup`.

## Installation

```sh
# Install a prebuilt binary (Linux/macOS, x86_64 and arm64)
sh -c "$(curl -fsSL https://raw.githubusercontent.com/emirhannaneli/crewup/main/install.sh)"

# Or build from source
cargo install --git https://github.com/emirhannaneli/crewup --locked
```

Windows is unsupported because crewup uses process groups and `/proc`.

## Usage

```sh
cd your-project  # Must be a Git repository
crew init        # Set up .crewup/, crewup.toml, MCP settings and rule blocks
crew doctor
crew             # Start the bridge and dispatcher and open the TUI
crew ask "Add 2FA to the login page"
```

Run `crew --help` for details.

## Versioning

crewup follows [Conventional Commits](https://www.conventionalcommits.org). release-please determines the next version
from commit messages (`fix:` for a patch, `feat:` for a minor release, and `feat!:` or `BREAKING CHANGE` for a major release).
Each merge to `main` updates a release PR. Merging that PR creates a tag and a GitHub release with binaries for each supported platform.
