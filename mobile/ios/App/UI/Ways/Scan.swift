import AVFoundation
import SwiftUI
import Vision

/// What's in the clipboard. `secret`: and nobody else should find it there afterwards.
@MainActor func pasted(secret: Bool = false) -> String {
    let text = UIPasteboard.general.string ?? ""
    if secret && !text.isEmpty { UIPasteboard.general.items = [] }
    return text
}

struct ScanScreen: View {
    let state: AppState
    private let camera: Bool
    @State private var status: AVAuthorizationStatus
    @State private var problem: String?
    @Environment(\.onTop) private var onTop
    @Environment(\.scenePhase) private var phase

    init(state: AppState) {
        self.state = state
        #if targetEnvironment(simulator)
        camera = false
        #else
        camera = AVCaptureDevice.default(for: .video) != nil
        #endif
        _status = State(initialValue: AVCaptureDevice.authorizationStatus(for: .video))
    }

    private var sight: Sight {
        if !camera { return .missing }
        switch status {
        case .authorized: return .on
        case .notDetermined: return .asking
        default: return .refused
        }
    }

    var body: some View {
        ScanPage(sight: sight, problem: problem, onAllow: { openPhoneSettings() }, onPaste: { paste() }, onBack: { state.back() }) {
            CameraPicture(
                on: onTop && phase == .active,
                // Not while a code that was found waits for an answer.
                looking: state.code == nil,
                onBroken: { problem = "The camera doesn't work right now. Copy the code on the computer and paste it here." },
                onCode: { use($0, scanned: true) }
            )
        }
        .task {
            if camera && status == .notDetermined {
                _ = await AVCaptureDevice.requestAccess(for: .video)
                status = AVCaptureDevice.authorizationStatus(for: .video)
            }
        }
        // Back from the phone's settings.
        .onChange(of: phase) { status = AVCaptureDevice.authorizationStatus(for: .video) }
    }

    private func paste() {
        use(pasted())
    }

    private func use(_ text: String, scanned: Bool = false) {
        problem = nil
        state.useCode(text, scanned: scanned, unknown: { problem = $0 })
    }
}

enum Sight { case on, asking, refused, missing }

struct ScanPage<Picture: View>: View {
    let sight: Sight
    var problem: String?
    var onAllow: () -> Void = {}
    var onPaste: () -> Void = {}
    var onBack: () -> Void = {}
    @ViewBuilder var picture: Picture

    var body: some View {
        Page("Scan a code", onBack: onBack) {
            view
            if let problem { BodyText(problem, goatty.dangerTone.front) }
            SectionTitle("On the computer")
            BodyText("Open goatty's settings, go to Network and choose Pair a phone. Then point the camera at the code.")
            commands
        }
        .bottom { QuietButton("Paste a code", .clipboardPaste, wide: true, action: onPaste) }
    }

    @ViewBuilder private var view: some View {
        switch sight {
        case .on, .asking:
            goatty.inset.c
                .aspectRatio(1, contentMode: .fit)
                .overlay { if sight == .on { picture } }
                .overlay { RoundedRectangle(cornerRadius: Round.large, style: .continuous).strokeBorder(Color.white.opacity(0.7), lineWidth: 2).padding(44) }
                .clipShape(.round(Round.extraLarge))
                .frame(maxWidth: 420)
                .frame(maxWidth: .infinity)
        case .refused:
            EmptyNote(.scanQrCode, "goatty can't use the camera", "It only looks for codes, and only on this page.") {
                QuietButton("Allow the camera", .check, action: onAllow)
            }
        case .missing:
            EmptyNote(.scanQrCode, "No camera here", "Copy the code on the computer and paste it below.")
        }
    }

    @ViewBuilder private var commands: some View {
        BodyText("goatty is at goatty.dev. On a computer without a screen, run goattyd, which comes with it. If both are in the same Tailscale network:", goatty.muted.c)
        CodeBlock("goattyd net pair --qr")
        BodyText("If both are in the same Wi-Fi:", goatty.muted.c)
        CodeBlock("goattyd net pair --lan --qr")
        BodyText("To connect over SSH:", goatty.muted.c)
        CodeBlock("goattyd ssh-code --qr")
    }
}

/// What the camera sees. `onCode` hears of a code once, until it was taken away.
private struct CameraPicture: UIViewRepresentable {
    let on: Bool
    let looking: Bool
    let onBroken: () -> Void
    let onCode: (String) -> Void

    func makeCoordinator() -> CodeScanner { CodeScanner() }

    func makeUIView(context: Context) -> CameraView {
        let view = CameraView()
        view.video.session = context.coordinator.session
        view.video.videoGravity = .resizeAspectFill
        view.isAccessibilityElement = true
        view.accessibilityLabel = "Camera picture"
        context.coordinator.onStarted = { [weak view] in view?.setNeedsLayout() }
        return view
    }

    func updateUIView(_ view: CameraView, context: Context) {
        let scanner = context.coordinator
        scanner.looking = looking
        scanner.onCode = onCode
        scanner.onBroken = onBroken
        scanner.run(on)
    }

    static func dismantleUIView(_ view: CameraView, coordinator: CodeScanner) { coordinator.run(false) }
}

private final class CameraView: UIView {
    override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
    var video: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }

    /// The picture stands the way the screen does.
    override func layoutSubviews() {
        super.layoutSubviews()
        let angle: CGFloat
        switch window?.windowScene?.interfaceOrientation ?? .portrait {
        case .landscapeRight: angle = 0
        case .landscapeLeft: angle = 180
        case .portraitUpsideDown: angle = 270
        default: angle = 90
        }
        if let connection = video.connection, connection.isVideoRotationAngleSupported(angle) { connection.videoRotationAngle = angle }
    }
}

/// Finds QR codes with the camera. Vision reads light ones on a dark terminal as well.
private final class CodeScanner: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate {
    let session = AVCaptureSession()
    /// Starting and stopping take their time.
    private let queue = DispatchQueue(label: "goatty.camera")
    /// Only on `queue`.
    private var ready = false
    private var broken = false
    /// Where the pictures are looked through.
    private let reading = DispatchQueue(label: "goatty.codes", qos: .userInitiated)

    // On the main thread, like what the camera finds.
    var looking = true
    var onCode: (String) -> Void = { _ in }
    var onBroken: () -> Void = {}
    var onStarted: () -> Void = {}
    private var last: String?
    private var seen: TimeInterval = 0

    func run(_ on: Bool) {
        queue.async { [self] in
            guard on else {
                if session.isRunning { session.stopRunning() }
                return
            }
            if broken || session.isRunning { return }
            if !ready { ready = configure() }
            guard ready else {
                broken = true
                DispatchQueue.main.async { self.onBroken() }
                return
            }
            session.startRunning()
            DispatchQueue.main.async { self.onStarted() }
        }
    }

    private func configure() -> Bool {
        let back = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back)
        guard let device = back ?? AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: device) else { return false }
        session.beginConfiguration()
        defer { session.commitConfiguration() }
        let output = AVCaptureVideoDataOutput()
        guard session.canAddInput(input) else { return false }
        session.addInput(input)
        guard session.canAddOutput(output) else { return false }
        session.addOutput(output)
        output.alwaysDiscardsLateVideoFrames = true
        output.setSampleBufferDelegate(self, queue: reading)
        return true
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput picture: CMSampleBuffer, from connection: AVCaptureConnection) {
        let request = VNDetectBarcodesRequest()
        request.symbologies = [.qr]
        try? VNImageRequestHandler(cmSampleBuffer: picture).perform([request])
        guard let text = request.results?.compactMap(\.payloadStringValue).first else { return }
        DispatchQueue.main.async { self.found(text) }
    }

    private func found(_ text: String) {
        guard looking else { return }
        let now = ProcessInfo.processInfo.systemUptime
        // Taken away and shown again, it's meant again.
        let again = text != last || now - seen > 1.5
        last = text
        seen = now
        if again { onCode(text) }
    }
}
