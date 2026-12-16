# rtc-rtcp 0.21.1, patched for IronTeams

This is `rtc-rtcp` 0.21.1 from crates.io (webrtc-rs, <https://github.com/webrtc-rs/rtc>, commit
`2a732df55ca4bcf26b80914fa0f570cfaf74cfcb`, path `rtc-rtcp`), under its own license, MIT or
Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`, copied from that commit). The workspace's
`Cargo.toml` puts it in place of the crates.io copy with `[patch.crates-io]`. Everything here is
the published crate as it is, except the one change below. The crate's own `Cargo.lock` and
`.cargo-ok` were left out; `.cargo_vcs_info.json` and `Cargo.toml.orig` are as published.

## The change: an application layer feedback that is no REMB stays raw

`packet::unmarshaller` read every payload-specific feedback with FMT=15 as a REMB. FMT=15 is any
application layer feedback (RFC 4585 §6.4); REMB is only one kind. A Microsoft video source
request (VSR, [MS-RTP] §2.2.12.2: PSFB, FMT=15, AFB type 1), or a dominant speaker notification
(type 3), failed that parse (`SsrcMustBeZero` or `MissingRembIdentifier`), and the error dropped
the whole RTCP datagram in `rtc`'s `SrtpHandler` before any interceptor saw it, a PLI in the same
compound packet too. So a native Teams viewer could not ask IronTeams's encoder for a key frame or
a size.

Now an FMT=15 packet that does not parse as a REMB comes back as a `RawPacket` (its bytes as they
came), and the rest of the compound packet parses. A valid REMB parses as before. IronTeams reads
the VSR from the `RawPacket` (`crates/calling/src/media/source_request.rs`, `feedback.rs`). The
test `test_packet_unmarshal_afb_not_remb` in `src/packet.rs` covers it (not run by the
workspace's CI, which does not build this crate's tests; `crates/calling` tests the same path).

```diff
--- a/src/packet.rs
+++ b/src/packet.rs
@@ -127,7 +127,16 @@
         PacketType::PayloadSpecificFeedback => match h.count {
             FORMAT_PLI => Box::new(PictureLossIndication::unmarshal(&mut in_packet)?),
             FORMAT_SLI => Box::new(SliceLossIndication::unmarshal(&mut in_packet)?),
-            FORMAT_REMB => Box::new(ReceiverEstimatedMaximumBitrate::unmarshal(&mut in_packet)?),
+            // IronTeams patch (PATCHES.md): FMT=15 is any application layer feedback (RFC 4585
+            // §6.4), not only REMB. One that is no REMB (a Microsoft video source request) is
+            // kept raw, so the rest of the compound packet still parses.
+            FORMAT_REMB => {
+                let mut raw = in_packet.copy_to_bytes(in_packet.remaining());
+                match ReceiverEstimatedMaximumBitrate::unmarshal(&mut raw.clone()) {
+                    Ok(remb) => Box::new(remb),
+                    Err(_) => Box::new(RawPacket::unmarshal(&mut raw)?),
+                }
+            }
             FORMAT_FIR => Box::new(FullIntraRequest::unmarshal(&mut in_packet)?),
             _ => Box::new(RawPacket::unmarshal(&mut in_packet)?),
         },
@@ -290,6 +299,44 @@
 
         Ok(())
     }
+
+    // IronTeams patch (PATCHES.md): an application layer feedback (PSFB FMT=15) that is no
+    // REMB, here a Microsoft video source request header, comes back raw, and the PLI after it
+    // in the same compound packet still parses.
+    #[test]
+    fn test_packet_unmarshal_afb_not_remb() -> Result<()> {
+        let afb: &[u8] = &[
+            0x8f, 0xce, 0x0, 0x6, // v=2, p=0, FMT=15, PSFB, len=6
+            0x0, 0x0, 0x0, 0x1, // sender=1
+            0x0, 0x0, 0x0, 0x2, // media=2 (a REMB's is 0)
+            0x0, 0x1, 0x0, 0x14, // AFB type 1 (VSR), length 20
+            0xff, 0xff, 0xff, 0xfe, // MSI: any
+            0x0, 0x7, 0x0, 0x0, // request id 7
+            0x0, 0x80, 0x0, 0x44, // version 0, key frame, no entries, entry length 0x44
+        ];
+        let pli: &[u8] = &[
+            0x81, 0xce, 0x0, 0x2, // PLI, len=2
+            0x0, 0x0, 0x0, 0x1, // sender=1
+            0x0, 0x0, 0x0, 0x2, // media=2
+        ];
+        let mut data = Bytes::from([afb, pli].concat());
+
+        let packets = unmarshal(&mut data)?;
+
+        assert_eq!(packets.len(), 2, "{packets:?}");
+        let raw = packets[0]
+            .as_any()
+            .downcast_ref::<RawPacket>()
+            .expect("the AFB is raw");
+        assert_eq!(&raw.0[..], afb);
+        let expected: Box<dyn Packet> = Box::new(PictureLossIndication {
+            sender_ssrc: 1,
+            media_ssrc: 2,
+        });
+        assert!(packets[1] == expected, "{:?}", packets[1]);
+
+        Ok(())
+    }
 
     // Round-trips a compound through packet::marshal -> packet::unmarshal ->
     // packet::marshal and asserts byte-stability, covering the in-place compound
```

## Upgrading webrtc-rs

When `webrtc`/`rtc` move past 0.21.1:

1. Check whether upstream `rtc-rtcp` already falls back to `RawPacket` (or an unknown packet) for
   an FMT=15 packet that is no REMB (`src/packet.rs`, `unmarshaller`). If it does, delete this
   directory and the `[patch.crates-io]` entry, and run `cargo update -p rtc-rtcp`.
2. Otherwise copy the new version's crate here as `third_party/rtc-rtcp-<version>-patched`, apply
   the diff above (it touches the `FORMAT_REMB` arm only), update the path in `[patch.crates-io]`,
   and update this file. A `[patch]` entry whose version no longer matches what `rtc` asks for is
   ignored by Cargo with a warning, so check `Cargo.lock` shows `rtc-rtcp` without a `source`.
3. Keep `crates/calling`'s test `a_compound_with_a_source_request_and_a_pli_reaches_the_encoder`
   green: it parses a compound packet through `rtc::rtcp` and fails without this change.
