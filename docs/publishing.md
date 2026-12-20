# Publish a yfiton release and update the AUR

This is an optional maintainer procedure. For day-to-day installs and
updates, use the [README instructions](../README.md#install).

GitHub CI builds the Manjaro Stable x86_64 package when you push a `v*` tag.
Publish the tested files to GitHub Releases, then update the AUR recipe
for `yfiton-bin`. The laptop repackages the prebuilt files without Cargo.

## Set up once

1. Sign in to GitHub CLI on the machine that will prepare releases. Run
   the script as a normal user on Arch or Manjaro with `base-devel`,
   `git`, `github-cli`, `gnupg`, `jq`, and `libarchive` installed.
2. Create a dedicated, passphrase-protected OpenPGP signing key locally.
   Use the **primary** fingerprint in the script and keep a copy where
   you can verify it independently of the release download.

   ```sh
   gpg --quick-generate-key 'Your Name <your@email>' ed25519 sign 2y
   gpg --list-secret-keys --fingerprint
   ```

3. Create an [AUR account](https://aur.archlinux.org/register). Generate a
   passphrase-protected SSH key for AUR and paste **only** the `.pub` file
   into **My Account → SSH Public Key**. On the first connection compare
   the server key to the [published AUR SSH fingerprints](https://aur.archlinux.org/).

   ```sh
   ssh-keygen -t ed25519 -f ~/.ssh/yfiton-aur
   ```

4. In GitHub, turn on [release immutability](https://docs.github.com/en/repositories/releasing-projects-on-github/enabling-immutable-releases)
   before the first release. Keep both private keys local.

## For each version

1. Push the version tag and wait for its [CI run](https://github.com/pajecawav/yfiton/actions/workflows/ci.yml)
   to pass. Use the run ID from the URL and the full signing fingerprint
   without spaces. For the already built `v0.2.0`:

   ```sh
   bash scripts/prepare-aur-release.sh v0.2.0 49106639960 YOUR_FINGERPRINT ~/yfiton-v0.2.0
   ```

   Choose a new output directory for each attempt. The script downloads the
   matching package and source archive, signs both, exports the public key,
   and generates and verifies the AUR recipe locally.

2. In [GitHub Releases](https://github.com/pajecawav/yfiton/releases), create
   a draft using the existing tag. Write the release notes and attach
   **every file** in the generated `release/` directory, then publish the
   draft. Keep the filenames: the AUR recipe uses that exact package and
   detached signature.

3. Test the released binary on updated Arch and Manjaro Stable systems
   before pushing the recipe. Check that the daemon starts in an isolated
   Wayland session and the client responds. To check the AUR build using
   the live release URLs, run `makepkg -s` in the generated `aur/` directory.
   Confirm it verifies the signature and builds `yfiton-bin` without Cargo.

4. For the first AUR publication, clone the empty recipe repository in a
   separate directory, then configure it to use the AUR key:

   ```sh
   GIT_SSH_COMMAND="ssh -i $HOME/.ssh/yfiton-aur -o IdentitiesOnly=yes" \
     git clone ssh://aur@aur.archlinux.org/yfiton-bin.git ~/yfiton-bin-aur
   cd ~/yfiton-bin-aur
   git config core.sshCommand "ssh -i $HOME/.ssh/yfiton-aur -o IdentitiesOnly=yes"
   ```

   Copy the generated `PKGBUILD` and `.SRCINFO` into the AUR checkout.
   Review both, then push them:

   ```sh
   cp ~/yfiton-v0.2.0/aur/{PKGBUILD,.SRCINFO} .
   git add PKGBUILD .SRCINFO
   git diff --cached
   git commit -m 'Update yfiton-bin to 0.2.0'
   git push origin HEAD:master
   ```

   Reuse this checkout for subsequent versions. For recipe-only fixes, bump
   the AUR `pkgrel` and regenerate `.SRCINFO` with `makepkg --printsrcinfo`.

## Install on the laptop

On the first install, download `yfiton-signing-key.asc` from the release
and compare its fingerprint with the one from your signing machine before
importing it. Use your regular user keyring, not `pacman-key`, for AUR
source verification:

```sh
gpg --show-keys --fingerprint yfiton-signing-key.asc
gpg --import yfiton-signing-key.asc
```

Then install or upgrade `yfiton-bin` with your AUR helper. If you already
installed the direct `yfiton` package, review the conflict prompt before
replacing it with `yfiton-bin`.
