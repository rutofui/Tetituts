# macOS P03 probe

Requires macOS 12 or later and Swift. From this directory:

```sh
swift build
swift run MacProbe status
swift run MacProbe capture
swift run MacProbe self-test
```

`status` only preflights Accessibility, input monitoring and event posting and lists active display IDs, Quartz global bounds and rotation. A false preflight does not distinguish denied from not yet authorized. Display IDs can change; bounds use Quartz's global coordinate space. The probe never requests permission or modifies settings. The terminal or executable identity used by macOS may affect permission results; this unsigned CLI is not a stable distribution identity.

`capture` is an explicit, five-second, listen-only mouse-down count. It does not inspect keyboard events or event contents, suppress input, or store anything. It refuses to create a tap if preflight fails; tap creation or continued operation can still fail. Zero clicks exits 3 and is not evidence of delivery. For a manual test, run it in an unlocked graphical session with pre-existing input-monitoring permission and click once within five seconds; compare the count and enabled result. Do not use it to test sensitive activity.

`self-test` requires existing post-event permission. It creates and focuses a temporary window, then posts a fixed click and ANSI A key down/up only to its own process. It verifies all four marked press and release events reached that focused window within two seconds and closes it. Run from an unlocked graphical session and leave the window focused; a nonzero exit is a failure or inconclusive result. It does not request permission. Verify both the reported result and visible focus; delivery varies with macOS permissions and execution identity.

Neither this probe nor its status establishes source suppression, delivery to other applications, release behavior, Finder compatibility, Retina/multiple-display correctness, revocation recovery, or sleep recovery. P03 is not complete until those are verified on hardware in an authorized session, including a denied-permission test and click/key delivery to a dedicated test application.

Apple references: [Quartz display services](https://developer.apple.com/documentation/coregraphics/quartz-display-services), [CGEvent tap creation](https://developer.apple.com/documentation/coregraphics/cgevent/tapcreate(tap:place:options:eventsofinterest:callback:userinfo:)), [input monitoring preflight](https://developer.apple.com/documentation/coregraphics/cgpreflightlisteneventaccess()).
