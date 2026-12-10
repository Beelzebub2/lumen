# Changelog

Notable changes to Lumen are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and version numbers follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.0.0] - 2026-12-10

First public release.

### Added

- Screen mirroring from an Android phone (Android 10 or later) to a browser on the same network. The phone encodes with its hardware H.264 encoder and streams over WebRTC.
- The phone serves the viewer page itself, so the PC needs only a browser. The page asks for a 6-digit PIN and reconnects on its own after a Wi-Fi drop or a sharing restart.
- PIN lockout: after 5 wrong PINs from one address, or 20 in total, PIN entry is locked for a minute.
- Quality presets. Maximum uses the phone's native resolution, the highest frame rate it offers, and up to 50 Mbps. High is 1080p, 60 fps and 16 Mbps, and Balanced is 720p, 30 fps and 8 Mbps. The bitrate adapts to the network.
- 90 and 120 fps when both the screen and the hardware encoder support it. If the encoder cannot keep up at full resolution, Lumen lowers the resolution and keeps the aspect ratio.
- Media over UDP (IPv4 or IPv6), with a TCP fallback when the PC blocks inbound UDP.
- Stats panel in the viewer with received and shown frame rate, monitor refresh rate, bitrate, codec, decoder, round trip time, jitter buffer, packet loss and dropped frames.
- Frame rate and bitrate readout in the phone app, measured by WebRTC, with a one-minute frame rate graph.
- Stop action in the sharing notification.

[Unreleased]: https://github.com/Beelzebub2/lumen/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/Beelzebub2/lumen/releases/tag/v1.0.0
