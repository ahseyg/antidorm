# Windows package drafts

Use a checkout of the stable release tag. Put the **published** Windows x64
executable and its `.sha256` sidecar in `dist` without renaming them. Check
that the digest matches the trusted release build. A matching sidecar alone
does not authenticate a release or prove the executable version.

From the repository root in PowerShell, substitute the actual tag:

```powershell
./package-windows.ps1 -Tag vX.Y.Z -Assets ./dist -Output ./target/packages
winget validate --manifest ./target/packages/winget
```

Use a fresh output directory each time. The script checks the tag against
Cargo.toml, the checksum and the x64 PE header. It writes three WinGet YAML
files and `scoop/antidorm.json`. It does not contact a registry or publish.
Review the pinned URL, digest, package names and license, then test install,
`antidorm --version`, upgrade and uninstall in a disposable Windows environment
before submitting to either registry. Check that the command resolves to the
packaged executable rather than an existing manual install.

For an offline test, run `cargo build --release --locked` and then
`./tests/package-windows.ps1`. The test uses local build bytes only; never
submit those hashes in place of a published release's hashes.
