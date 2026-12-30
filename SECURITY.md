# Security

## Report a problem

Please do not open a public issue. Use
[Report a vulnerability](https://github.com/unarr-hq/unarr/security/advisories/new)
instead: only the maintainer can read it.

Say which version and which application it concerns, what an attacker needs,
and how to reproduce it. Remove API keys, passwords and host names first, and
do not attach a database or `config.xml`: they hold credentials.

## Which versions get fixes

The latest release. Older ones get no fixes of their own: update to the
latest.

## Good to know

- Do not expose Unarr to the internet. If you need it from outside, use a VPN
  or a reverse proxy with its own login.
- Backups and the `/config` folder hold your API keys and the credentials of
  your indexers and download clients. Keep them private.
- If the problem is also in the original Sonarr, Radarr, Lidarr or Prowlarr,
  please report it to that project too.
