# Downloads from the launcher ignore the desktop proxy, and the log is lost

A player started from the launcher has no `*_proxy` variables, so yt-dlp connects directly. Where
YouTube answers only through a proxy, every download times out, although `org.gnome.system.proxy`
holds the right one.

The cause of a failure is also lost: log messages go to stdout, which is `/dev/null` for a launcher
start.

- Without proxy variables of its own the player takes the proxy from the GNOME settings for yt-dlp,
  at every start of a download. A proxy in the yt-dlp config still wins.
- Messages also go to `~/.local/state/khz-player/khz-player.log`, the cause of a failed download
  included.
