# Releasing Tarn

## Every push to `main` is a release

A push to `main` starts [release.yml](../.github/workflows/release.yml), even when only docs changed. It can also be started by hand from the Actions tab. It does not wait for CI, so check that CI is green before you push or merge.

1. **Version.** The base version comes from `src-tauri/tauri.conf.json`. The build number is one more than the highest existing `v<base>-build.N` tag, so the app version looks like `0.3.0+20` and the tag like `v0.3.0-build.20`.
2. **Draft.** A draft release is created. Users don't see it yet.
3. **Builds.** Windows, Linux and macOS build for x64 and ARM64 and attach their packages to the draft. Android and iOS are attached when they succeed, but don't hold up the release when they fail.
4. **Publish.** When all desktop builds succeed, `latest.json` is uploaded and the draft becomes the latest release. Installed copies read that file and offer the update.

If a desktop build fails, nothing is published. Re-run the failed jobs from the Actions tab, or push a fix.

Releases run one at a time. If several pushes wait in line, GitHub keeps only the newest one and cancels the others. Its release contains their changes too.

The same push also builds the `ghcr.io/rexsystems/tarn-server` image ([server.yml](../.github/workflows/server.yml)).

**New base version:** change `version` in `src-tauri/tauri.conf.json`, and in `src-tauri/Cargo.toml` and `package.json` to match. Build numbers start again at 1.

**Bad release:** push a fix. Until it is out, edit the last good release on GitHub and tick "Set as the latest release", so nobody else is offered the bad one. People who already updated keep it until the fix.

**Secrets:** `TAURI_SIGNING_PRIVATE_KEY` signs the updates (`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` is for a key with a password). Installed copies accept only that key, so keep a backup. `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD` and `ANDROID_KEY_ALIAS` sign the APK. Without them, CI makes its own key and keeps it in the Actions cache.

## winget, Homebrew and AUR

Nothing is sent to these automatically. A script writes the files for a published release. It needs Node.js and a signed-in [`gh`](https://cli.github.com):

```sh
node .github/package-manifests.mjs v0.3.0-build.20 ../tarn-packages
```

It writes `winget/`, `homebrew/` and `aur/` in that folder, with the download links and the SHA-256 sums GitHub reports. Names, descriptions and dependencies are in [package-manifests.json](../.github/package-manifests.json).

The files link to one exact release, so don't delete a release that a package points at. Tarn updates itself on Windows and macOS, so winget and Homebrew don't need every build.

### winget

1. Check the files: `winget validate --manifest ../tarn-packages/winget`
2. Try the install. Local manifests have to be allowed once, from an administrator terminal: `winget settings --enable LocalManifestFiles`. Then run `winget install --manifest ../tarn-packages/winget`
3. Fork [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs) and copy the three files to `manifests/r/RexSystems/Tarn/<version>/`, for example `manifests/r/RexSystems/Tarn/0.3.0+20/`
4. Open a pull request with only that version. The first time, a bot asks you to accept Microsoft's contributor agreement. Then automatic checks run and a moderator reviews it

### Homebrew

The cask goes in our own tap, a public repository named `rexsystems/homebrew-tap`, which has to be created first. Homebrew's main cask repository requires apps to pass Gatekeeper, and Tarn is not notarized.

1. Copy `homebrew/Casks/tarn.rb` to `Casks/tarn.rb` in the tap
2. On a Mac, try it with `brew install --cask rexsystems/tap/tarn`, which is also the command for users
3. Commit and push. For a later release, replace the file

### AUR

Tarn still shows that an update exists on Arch. Installing it from the app answers that the package manager has to do it. That check is newer than 0.3.0 build 20, so don't package that build or an older one.

You need an [AUR](https://aur.archlinux.org) account with an SSH key, and an Arch system to test on.

1. `git clone ssh://aur@aur.archlinux.org/tarn-bin.git` (an empty repository the first time)
2. Copy `aur/PKGBUILD` and `aur/.SRCINFO` into it
3. Run `makepkg -si` and start Tarn. If you changed the PKGBUILD, run `makepkg --printsrcinfo > .SRCINFO`
4. Commit both files and push to `master`

Every release needs a new push here, because pacman installs the package and Tarn can't replace it.
