import Foundation
import MyMouseMacCore

@MainActor
final class AppModel: ObservableObject {
    @Published var pairingCode: String = "------"
    @Published var pairingState: PairingState = .idle
    @Published var trustedPeers: [TrustedPeer] = []
    @Published var statusMessage: String = "Scaffold only. Run on macOS to wire permissions and transport."

    let permissions = PermissionCoordinator()
    private let pairing = PairingController()
    private let trustStore = TrustStore()

    func refresh() {
        permissions.refresh()
        trustedPeers = (try? trustStore.load()) ?? []
    }

    func beginPairing() {
        let session = pairing.beginLocalSession(deviceID: UUID().uuidString, deviceName: Host.current().localizedName ?? "Mac")
        pairingCode = session.code
        pairingState = pairing.state
        statusMessage = "Pairing session created. QR/transport wiring is scaffolded."
    }

    func approvePairing() {
        pairing.approve()
        pairingState = pairing.state
        // Scaffold guard: do NOT persist anything yet. The transport/TLS
        // pinning is not wired, so there is no real peer certificate to pin;
        // writing a placeholder entry (as an earlier scaffold did) would
        // pollute the real trust store with a non-pairable device that holds
        // an `input` capability grant. Trust is persisted only after a real
        // pinned handshake exists.
        statusMessage = "Approval recorded in the pairing session. Trust is not persisted yet: transport/TLS pinning is not wired."
    }

    func rejectPairing() {
        pairing.reject()
        pairingState = pairing.state
        statusMessage = "Pairing rejected."
    }
}
