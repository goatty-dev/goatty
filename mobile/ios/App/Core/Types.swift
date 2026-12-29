// The core's names. Some are SwiftUI's as well, or the app's own: those get
// another one here, so that no file has to say which it means.
@_exported import GoattyCore

typealias CoreApp = GoattyCore.App
typealias Settings = GoattyCore.Settings
typealias Notice = GoattyCore.Notice
typealias Modifier = GoattyCore.Modifier
typealias Agent = GoattyCore.Agent
typealias Cursor = GoattyCore.Cursor
typealias Side = GoattyCore.Side
typealias Area = GoattyCore.Area
typealias Selected = GoattyCore.Selected
typealias Opening = GoattyCore.Opening
typealias Shown = GoattyCore.Shown
typealias Activity = GoattyCore.Activity
typealias Found = GoattyCore.Found
typealias Address = GoattyCore.Address
typealias Host = GoattyCore.Host
typealias Output = GoattyCore.Output
typealias Resume = GoattyCore.Resume
typealias Target = GoattyCore.Target
typealias Progress = GoattyCore.Progress

/// The host inside the app, to test without a computer. Only debug builds offer it.
let DEMO = "demo"

extension HostView: Identifiable { public var id: String { host.id } }
extension Question: Identifiable {}
extension SshKey: Identifiable {}
extension TabView_: Identifiable {}
extension WorkspaceCard: Identifiable { public var id: String { uid } }
extension Notice: Identifiable { public var id: String { "\(key) \(at)" } }

/// goatty's tabs. SwiftUI has a `TabView` too.
typealias TabView_ = GoattyCore.TabView
