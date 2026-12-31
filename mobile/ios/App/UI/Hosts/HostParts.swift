import SwiftUI

/// A host's sign in its own color; the dot on it says how the connection is.
struct HostTile: View {
    let host: HostView
    var size: CGFloat = 38
    var state = true

    var body: some View {
        let (front, back) = shades(host.color.c)
        return IconTile(host.icon(), tint: front, size: size, back: back, badge: state ? host.color() : nil)
    }
}

/// The host something is on, marked with its color.
struct HostFact: View {
    let host: HostView
    let hosts: [HostView]

    var body: some View {
        let name = hosts.nameOf(host.host)
        // A limit takes all of its width, so only a long name gets one.
        Fact(host.icon(), name, whole: true, tint: host.color.c, most: name.count > 20 ? 150 : nil)
    }
}

/// The host and the folder something runs in.
struct Place: View {
    let host: HostView?
    let hosts: [HostView]
    let folder: String?
    var since: UInt64 = 0

    var body: some View {
        Facts {
            if let host { HostFact(host: host, hosts: hosts) }
            if let folder, !folder.isEmpty { Fact(.folderOpen, shortPath(folder), path: true) }
            if since > 0 { Fact(.history, ago(since), whole: true) }
        }
    }
}
