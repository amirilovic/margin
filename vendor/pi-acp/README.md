# pi-acp

`pi-acp.mjs` is [pi-acp](https://github.com/svkozak/pi-acp) 0.0.36 (MIT), the adapter that lets an ACP
client talk to the Pi coding agent. It is one ES module, built with `bun build --target=bun` from the
npm package and its three direct dependencies (zod, cross-spawn, @agentclientprotocol/sdk). Margin embeds it
in the app and writes it into its Pi folder, so the only thing it downloads for Pi is the Pi archive.

Margin runs it with the Pi binary itself: `BUN_BE_BUN=1 pi pi-acp.mjs`. The Pi release is a bun
executable, and `BUN_BE_BUN=1` makes it behave as bun.

To rebuild or change the version, edit `package.json`, run `npm install --package-lock-only` here,
then run `scripts/vendor-pi-acp.sh`. The script installs from the lockfile and writes `pi-acp.mjs`.
Licences are in `licenses/` (`MIT-pi-acp.txt`, `pi-acp-dependencies.txt`,
`Apache-2.0-agentclientprotocol-sdk.txt`) and are listed in `THIRD-PARTY-NOTICES.md`.
