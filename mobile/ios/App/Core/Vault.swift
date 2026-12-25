import CryptoKit
import Foundation
import Security

/// Passwords and imported keys, in the phone's keychain. Nothing of it leaves
/// the phone, not in a backup either.
final class Vault: @unchecked Sendable {
    private static let secrets = "goatty-vault"
    private static let ssh = "goatty-ssh"

    private func query(_ service: String, _ name: String?) -> [CFString: Any] {
        var q: [CFString: Any] = [kSecClass: kSecClassGenericPassword, kSecAttrService: service]
        if let name { q[kSecAttrAccount] = name }
        return q
    }

    private func read(_ service: String, _ name: String) throws -> Data? {
        var q = query(service, name)
        q[kSecReturnData] = true
        q[kSecMatchLimit] = kSecMatchLimitOne
        var out: CFTypeRef?
        switch SecItemCopyMatching(q as CFDictionary, &out) {
        case errSecSuccess: return out as? Data
        case errSecItemNotFound: return nil
        case let status: throw Self.error(status)
        }
    }

    private func write(_ service: String, _ name: String, _ value: Data) throws {
        // Connections are made again for a moment after the phone was locked.
        let new: [CFString: Any] = [kSecValueData: value, kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]
        var status = SecItemUpdate(query(service, name) as CFDictionary, new as CFDictionary)
        if status == errSecItemNotFound { status = SecItemAdd(query(service, name).merging(new) { $1 } as CFDictionary, nil) }
        if status != errSecSuccess { throw Self.error(status) }
    }

    private static func error(_ status: OSStatus) -> PlatformError {
        if status == errSecUserCanceled { return .Cancelled }
        return .Failed(why: "The phone's keychain says: \(SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)")")
    }

    /// Nil: there's nothing under this name.
    func get(_ name: String) throws -> Data? { try read(Self.secrets, name) }
    func put(_ name: String, _ value: Data) throws { try write(Self.secrets, name, value) }
    func delete(_ name: String) { SecItemDelete(query(Self.secrets, name) as CFDictionary) }

    /// All of it.
    func clear() { for s in [Self.secrets, Self.ssh] { SecItemDelete(query(s, nil) as CFDictionary) } }

    // ---- SSH keys that can't be read out ----

    /// Returns the public half as `SubjectPublicKeyInfo`. What's kept is only
    /// of use to this phone's Secure Enclave.
    func createKey(_ id: String) throws -> Data {
        if SecureEnclave.isAvailable {
            guard let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly, .privateKeyUsage, nil) else {
                throw PlatformError.Failed(why: "The phone can't make a key.")
            }
            let key = try SecureEnclave.P256.Signing.PrivateKey(accessControl: access)
            try write(Self.ssh, id, key.dataRepresentation)
            return key.publicKey.derRepresentation
        }
        #if targetEnvironment(simulator)
        let key = P256.Signing.PrivateKey()
        try write(Self.ssh, id, key.rawRepresentation)
        return key.publicKey.derRepresentation
        #else
        throw PlatformError.Failed(why: "This phone has no secure hardware for keys.")
        #endif
    }

    func deleteKey(_ id: String) { SecItemDelete(query(Self.ssh, id) as CFDictionary) }

    /// ECDSA with SHA-256, in ASN.1.
    func sign(_ id: String, _ data: Data) throws -> Data {
        guard let kept = try read(Self.ssh, id) else {
            throw PlatformError.Failed(why: "The key is no longer on this phone. Create a new one and set it up again.")
        }
        #if targetEnvironment(simulator)
        if !SecureEnclave.isAvailable { return try P256.Signing.PrivateKey(rawRepresentation: kept).signature(for: data).derRepresentation }
        #endif
        return try SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: kept).signature(for: data).derRepresentation
    }
}
