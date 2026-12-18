An early release of FetchFerret. Expect rough edges, and please report them.

## Which file do I want?

| Platform                            | Download                                                                                                                                                                                     |
| ----------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Windows**                         | `FetchFerret_*_x64-setup.exe` (installer for your user, no admin needed). Or `FetchFerret_*_x64_en-US.msi`. A plain `fetchferret.exe` is attached too, if you'd rather not install anything. |
| **macOS** (Apple silicon and Intel) | `FetchFerret_*_universal.dmg`                                                                                                                                                                |
| **Linux**                           | `.AppImage` (run `chmod +x` on it first), `.deb` or `.rpm`                                                                                                                                   |

## Status

- **Windows** is the platform this has been built and tested on.
- **macOS and Linux** builds are provided, but nobody has run them yet. They might not work.

## These builds aren't code-signed

That is expected for now, and your system will warn you.

- **Windows:** SmartScreen says "Windows protected your PC". Choose **More info**, then **Run anyway**.
- **macOS:** it says the app can't be opened. Right-click the app and choose **Open**, or run
  `xattr -dr com.apple.quarantine /Applications/FetchFerret.app`.
- **Linux:** nothing to do beyond making the AppImage executable.
