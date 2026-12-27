# YetAnotherSSHClient

YetAnotherSSHClient is a lightweight and fast open-source SSH client designed for developers and system administrators.

<div align="center">

[![Latest release](https://img.shields.io/github/v/release/megoRU/YetAnotherSSHClient?style=flat-square&label=release&labelColor=30363d&sort=semver)](https://github.com/megoRU/YetAnotherSSHClient/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/megoRU/YetAnotherSSHClient/total?style=flat-square&label=downloads&labelColor=30363d)](https://github.com/megoRU/YetAnotherSSHClient/releases)
[![Stars](https://img.shields.io/github/stars/megoRU/YetAnotherSSHClient?style=flat-square&label=stars&labelColor=30363d)](https://github.com/megoRU/YetAnotherSSHClient/stargazers)
[![License](https://img.shields.io/github/license/megoRU/YetAnotherSSHClient?style=flat-square&label=license&labelColor=30363d)](LICENSE)
[![UI framework: GPUI](https://img.shields.io/badge/UI-GPUI-6e56cf?style=flat-square&labelColor=30363d)](https://www.gpui.rs/)

</div>

---

## ⬇️ Download latest version

|  Platform  |  Architecture  |                                                         Download                                                         |
|:----------:|:--------------:|:------------------------------------------------------------------------------------------------------------------------:|
| 🪟 Windows |      x64       |   [**Download**](https://github.com/megoRU/YetAnotherSSHClient/releases/latest/download/YASSH-Client-windows-x64.exe)    |
|  🐧 Linux  |   x64 (DEB)    |   [**Download**](https://github.com/megoRU/YetAnotherSSHClient/releases/latest/download/YASSH-Client-linux-amd64.deb)    |
|  🐧 Linux  |   x64 (RPM)    |   [**Download**](https://github.com/megoRU/YetAnotherSSHClient/releases/latest/download/YASSH-Client-linux-x86_64.rpm)   |
|  🐧 Linux  | x64 (AppImage) | [**Download**](https://github.com/megoRU/YetAnotherSSHClient/releases/latest/download/YASSH-Client-linux-amd64.AppImage) |
|  🍎 macOS  |     ARM64      |   [**Download**](https://github.com/megoRU/YetAnotherSSHClient/releases/latest/download/YASSH-Client-macos-arm64.dmg)    |

> More builds for different architectures are available in [Releases](https://github.com/megoRU/YetAnotherSSHClient/releases).

---

## 🖼️ Screenshots

> [View all screenshots](https://github.com/megoRU/YetAnotherSSHClient/tree/main/images)

### SSH

![SSH](https://github.com/megoRU/YetAnotherSSHClient/blob/main/images/DarkServer.png?raw=true)

---

# Why YetAnotherSSHClient is [better](https://www.youtube.com/watch?v=tEFU46jYVOI) than Termius:

| Criteria         | YetAnotherSSHClient   | Termius                             |
|------------------|-----------------------|-------------------------------------|
| Memory usage     | ~35 MB                | ~500 MB                             |
| Startup speed    | Ultra Fast            | Slower                              |
| Interface        | Responsive            | May lag on heavy use                |
| Backups / Sync   | Free                  | Paid                                |
| License          | Open-source           | Closed-source                       |
| Subscription     | No                    | Yes (~$10/month)                    |   
| Source code      | Public                | Proprietary                         |
| Cross-platform   | Windows, Linux, macOS | Windows, Linux, macOS, iOS, Android |
| Account required | No                    | Yes                                 |
| SFTP support     | Yes                   | Yes                                 |
| S3 support       | Yes                   | No                                  |
| Port forwarding  | Yes                   | Yes                                 |
| MCP Server       | Yes                   | No                                  |
| Local Terminal   | Yes                   | No                                  |

> All features are free and available without any limitations.
---

## ⚙️ Configuration

App preferences, connection profiles and folders share one configuration file.

- Windows — `%USERPROFILE%\.minissh_config.json`
- Linux / macOS — `~/.minissh_config.json`

On upgrade, the app automatically imports preferences from `.minissh_gpui.json`.
These preferences take precedence over matching settings in the main file.
The app removes the old file after verifying the saved configuration.

---

## ⚠️ macOS

If you see the "App is damaged" error, run:

```bash
sudo xattr -cr "/Applications/YASSH Client.app"
```

[//]: # (## 🔐 Code signing policy)

[//]: # ()
[//]: # (Free code signing is provided by [SignPath.io]&#40;https://signpath.io&#41;, certificate by SignPath Foundation. &#40;Not yet&#41;)

[//]: # ()
[//]: # (Committers and reviewers:)

[//]: # ([megoRU]&#40;https://github.com/megoRU&#41;)

[//]: # ()
[//]: # (Approvers:)

[//]: # ([megoRU]&#40;https://github.com/megoRU&#41;)

[//]: # ()
[//]: # (All changes are manually reviewed before being included in a release.)

[//]: # ()
[//]: # (All release artifacts are built from the public repository.)

[//]: # ()
[//]: # (AI-assisted code may be used, but all contributions are verified by the repository owner.)

## 🔒 Privacy

This application does not collect, store, or transmit user data. All operations are performed locally unless explicitly initiated by the user (e.g. SSH connections).

The application may send limited technical telemetry to our server for statistics, security, and abuse prevention:

1. Operating system
2. Application version
3. Anonymous client identifier
4. IP address

The IP address is **hashed when stored in the database** and is not shared with third parties. The hashed IP address is used solely to detect and prevent attempts to manipulate application statistics and other forms of abuse.

Telemetry does not contain SSH credentials, connection data, files, commands, or any other user content.

## 📄 License

This project is licensed under the GNU General Public License v3.0 (GPL-3.0).

## 💳 Support

- [Boosty](https://boosty.to/megoru)
