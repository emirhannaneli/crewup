# crewdeck

Aynı projede çalışan Claude Code, Codex ve Antigravity oturumlarının birbirine mesaj atıp iş bölümü yapabildiği yerel ekip ortamı. Tek Rust ikilisi: MCP köprüsü, uyandırma santrali ve TUI. Komut: `crew` (ya da `crewdeck`).

## Kurulum

```sh
# hazır ikili (Linux/macOS, x86_64 ve arm64)
sh -c "$(curl -fsSL https://raw.githubusercontent.com/emirhannaneli/crewdeck/main/install.sh)"

# ya da kaynaktan
cargo install --git https://github.com/emirhannaneli/crewdeck --locked
```

Windows desteklenmiyor (süreç grubu ve `/proc` kullanımı).

## Kullanım

```sh
cd projen        # git deposu olmalı
crew init        # .crewdeck/, crewdeck.toml, MCP ayarları, kural blokları
crew doctor
crew             # köprüyü + santrali başlatır, TUI açar
crew ask "login sayfasına 2FA ekle"
```

Ayrıntı: `crew --help`.

## Sürümleme

[Conventional Commits](https://www.conventionalcommits.org) kullanılır; sürüm numarasını release-please belirler
(`fix:` patch, `feat:` minor, `feat!:` / `BREAKING CHANGE` major). `main`'e her birleşmede bir release PR güncellenir;
o PR birleştirilince etiket, GitHub release ve platform ikilileri oluşur.
