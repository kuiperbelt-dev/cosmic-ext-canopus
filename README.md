<img src="https://raw.githubusercontent.com/kuiperbelt-dev/cosmic-ext-canopus/main/res/dev.kuiperbelt.Canopus.svg" alt="" width="96" align="right">

# Canopus

Encrypted, automatic backups of your files to a USB disk or a server. BorgBackup, which Linux users have trusted for years, does the work, and an app that feels like Time Machine makes it easy.

[Manual](https://github.com/kuiperbelt-dev/cosmic-ext-canopus/blob/main/docs/MANUAL.md) · [kuiperbelt.dev/canopus](https://kuiperbelt.dev/canopus/) · [What's new](https://github.com/kuiperbelt-dev/cosmic-ext-canopus/blob/main/CHANGELOG.md)

![A folder as it was in an earlier backup, with the list of backup times](https://raw.githubusercontent.com/kuiperbelt-dev/cosmic-ext-canopus/main/docs/images/past.png)

Look through your folders as they were on any backup day, see the earlier versions of a file and what changed between two backups, and restore one file or all of them. Each backup only takes the room of what changed.

## Install

For Pop!_OS, Ubuntu 24.04 or newer, Debian 13, and Fedora 44 and 45, on 64-bit Intel and AMD processors. Canopus is made for COSMIC.

On Pop!_OS, Ubuntu and Debian, add my package source once, and you get updates with the rest of your system:

```sh
wget https://apt.kuiperbelt.dev/kuiperbelt-archive.deb
sudo apt install ./kuiperbelt-archive.deb
sudo apt update
sudo apt install cosmic-ext-canopus
```

After that all my apps are in COSMIC Store too.

On Fedora:

```sh
sudo curl -Lo /etc/yum.repos.d/kuiperbelt.repo \
  https://dnf.kuiperbelt.dev/kuiperbelt.repo
sudo dnf install cosmic-ext-canopus
```

To install without the package source, download the `.deb` from the [releases page](https://github.com/kuiperbelt-dev/cosmic-ext-canopus/releases), open a terminal in that folder and run `sudo apt install ./cosmic-ext-canopus_*_amd64.deb`. The Fedora `.rpm` is on the same page.

## First steps

Plug in a USB disk and open Canopus. Pick the disk, check what will be backed up, and save the recovery key somewhere that is not this computer: if the computer is lost, only that key opens the backups. Then click **Start the first backup**.

After that it goes on by itself, every hour unless you choose otherwise. **Show in the panel**, in the settings, adds a panel icon with the last and next backup.

| Key | Does |
|---|---|
| Ctrl+F | Search the backups |
| Space | Preview |
| Ctrl+I | Versions of a file |
| Ctrl+R | Restore |
| Ctrl+Z | Undo restore |
| Ctrl+? | All keys |

## Known limits

- Backups run while you are signed in.
- It backs up to one place.
- A database that a program has open is saved as it is at that moment, and may not open again after a restore.
- It backs up the folders you choose, not the whole system. Apps are not in a backup, only a list of them.
- A server needs BorgBackup installed on it.
- English only for now.

## Privacy and files

Canopus doesn't collect anything. It connects only to the server you choose.

| Where | What |
|---|---|
| `~/.config/cosmic-ext-canopus/` | Settings |
| `~/.local/share/cosmic-ext-canopus/` | A list of what is in the backups, with file names, so that they open quickly. Also a list of your installed apps, a locked copy of your backups' key file, and the key for your server |
| `~/.local/state/cosmic-ext-canopus/` | What the last backups did: times and sizes |
| `~/.cache/cosmic-ext-canopus/` | Working files of BorgBackup, safe to delete |
| Your keyring | The recovery key |

## Build it yourself

You need a current stable [Rust](https://rustup.rs), BorgBackup 1.4 and the build packages listed in [debian/control](https://github.com/kuiperbelt-dev/cosmic-ext-canopus/blob/main/debian/control).

```sh
git clone https://github.com/kuiperbelt-dev/cosmic-ext-canopus
cd cosmic-ext-canopus
just build-release
sudo just install
```

## Feedback and contributing

My apps don't phone home, so I only know what you tell me. What broke, what's missing, what gets on your nerves? [Send feedback](https://kuiperbelt.dev/feedback/) or open an [issue](https://github.com/kuiperbelt-dev/cosmic-ext-canopus/issues). Tell me if you like something, too.

If you like to tinker, it's all here. Take Canopus apart, build your own version, send me a pull request. [docs/DESIGN.md](https://github.com/kuiperbelt-dev/cosmic-ext-canopus/blob/main/docs/DESIGN.md) explains how it works inside.

## License

GPL-3.0-or-later, see [LICENSE](https://github.com/kuiperbelt-dev/cosmic-ext-canopus/blob/main/LICENSE). The licenses of the libraries it is built with are in [THIRD-PARTY-LICENSES.md](https://github.com/kuiperbelt-dev/cosmic-ext-canopus/blob/main/THIRD-PARTY-LICENSES.md).

COSMIC is a trademark of System76, Inc. Canopus is an independent project and is not affiliated with or endorsed by System76.

This project was written with substantial help from AI coding tools, and reviewed and tested by a human.
