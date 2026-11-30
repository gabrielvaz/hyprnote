// swift-tools-version:5.9

import PackageDescription

// The target name is the Swift module name, and it must differ from every other
// swift-rs package linked into the app. Packages that shared the module `swift_lib` and a
// `lib.swift` file mangled their `private` types identically, so the linker coalesced
// their outlined copy/destroy helpers and lazy witness-table caches across packages.
// Apple Speech then destroyed its `StatusPayload` with Soniqo's larger layout and
// crashed in `startLiveJSON` (EXC_BAD_ACCESS in swift_bridgeObjectRelease).

let package = Package(
  name: "apple-speech-swift",
  platforms: [.macOS("14.2")],
  products: [
    .library(
      name: "apple-speech-swift",
      type: .static,
      targets: ["AppleSpeechBridge"])
  ],
  dependencies: [
    .package(
      url: "https://github.com/Brendonovich/swift-rs",
      revision: "01980f981bc642a6da382cc0788f18fdd4cde6df")
  ],
  targets: [
    .target(
      name: "AppleSpeechBridge",
      dependencies: [
        .product(name: "SwiftRs", package: "swift-rs")
      ],
      path: "src"
    )
  ]
)
