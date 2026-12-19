An early release of FetchFerret. Expect rough edges, and please report them.

## Which file do I want?

Files are named `FetchFerret-<version>-<platform>`.

| Platform                            | Download                                                                                                                                                                           |
| ----------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Windows**                         | `-windows-x64-setup.exe` (installer for your user, no admin needed). Or `-windows-x64.msi`. `-windows-x64-portable.exe` runs without installing anything.                          |
| **macOS** (Apple silicon and Intel) | `-macos.dmg`                                                                                                                                                                       |
| **Linux**                           | `-linux-x64.AppImage` (run `chmod +x` on it first), `.deb` or `.rpm`                                                                                                               |
| **Command line** (for CI)           | `FetchFerret-cli-<version>-<platform>`: a `.zip` for Windows, a `.tar.gz` for Linux and macOS. It holds `ferret`, which needs no installer. See the README's Command line section. |

## Status

- **Windows** is the platform this has been built and tested on.
- **macOS and Linux** builds are provided, but nobody has run them yet. They might not work.

## These builds aren't code-signed

That is expected for now, and your system will warn you.

- **Windows:** SmartScreen says "Windows protected your PC". Choose **More info**, then **Run anyway**.
- **macOS:** it says the app can't be opened. Right-click the app and choose **Open**, or run
  `xattr -dr com.apple.quarantine /Applications/FetchFerret.app`.
- **Linux:** nothing to do beyond making the AppImage executable.
