import Foundation
import LocalAuthentication
import Security

/// Where a phone that is an admin device keeps the fleet's root key (docs/security.md,
/// "The Root Key on a Phone"): one Keychain item, this device only, never
/// in a backup or another device's Keychain, readable only while the
/// phone has a passcode and only after Face ID, Touch ID or the passcode
/// says the person is here. One check covers one change (or one reading
/// of the activity), which may read the key more than once: the Rust core
/// says which change each reading is for and calls `forget()` when the
/// change is done, and the app calls it when the phone locks or the app
/// leaves the foreground, so the next change, and any other change
/// started meanwhile, asks again.
///
/// The system's question says the change ("Remove studio from your
/// fleet") wherever it shows words: with Touch ID, and when it asks for
/// the passcode. Face ID's own sheet shows none. Only this app can read
/// the item (the Keychain keeps it for the app's own access group), so
/// the words are always the app's.
///
/// The Rust core asks for the key when it signs, and lets it go when done:
/// it is never written to the app's folder.
/// How long routine fleet management stays unlocked in the foreground before
/// asking for Face ID, Touch ID, or the passcode again. High-impact changes
/// (removing a device, changing managers, rotating keys) always ask fresh.
enum AdminUnlockWindow: String, CaseIterable, Identifiable {
    case askEveryTime = "ask"
    case minutes15 = "15m"
    case hour1 = "1h"

    var id: String { rawValue }

    var name: String {
        switch self {
        case .askEveryTime: return "Ask Every Time"
        case .minutes15: return "15 Minutes"
        case .hour1: return "1 Hour"
        }
    }

    var duration: TimeInterval? {
        switch self {
        case .askEveryTime: return nil
        case .minutes15: return 15 * 60
        case .hour1: return 60 * 60
        }
    }

    private static let key = "admin.unlockWindow"

    static var current: AdminUnlockWindow {
        get {
            guard let raw = UserDefaults.standard.string(forKey: key),
                let value = AdminUnlockWindow(rawValue: raw)
            else { return .minutes15 }
            return value
        }
        set {
            UserDefaults.standard.set(newValue.rawValue, forKey: key)
        }
    }
}

@MainActor
final class AdminUnlockChoice: ObservableObject {
    static let shared = AdminUnlockChoice()
    @Published var window: AdminUnlockWindow {
        didSet {
            AdminUnlockWindow.current = window
            onChanged?(window)
        }
    }
    var onChanged: ((AdminUnlockWindow) -> Void)?

    private init() {
        window = AdminUnlockWindow.current
    }
}

final class RootKeyKeychain: RootKeyStore, @unchecked Sendable {
    private let service = "com.paceremote.app.root-key"
    private let account: String
    /// "phone" or "iPad", for what it says.
    private let word: String
    private let lock = NSLock()
    private var context: LAContext?
    private var checked = Date.distantPast
    var onStateChanged: (@Sendable (Bool) -> Void)?

    /// Remaining minutes in the foreground Admin Unlock session, or `nil` when locked/expired.
    var remainingMinutes: Int? {
        lock.lock()
        guard let duration = AdminUnlockWindow.current.duration, context != nil else {
            let had = context != nil
            if had {
                context?.invalidate()
                context = nil
            }
            let notify = had ? onStateChanged : nil
            lock.unlock()
            notify?(false)
            return nil
        }
        let left = duration - Date().timeIntervalSince(checked)
        if left <= 0 {
            context?.invalidate()
            context = nil
            let notify = onStateChanged
            lock.unlock()
            notify?(false)
            return nil
        }
        lock.unlock()
        return max(1, Int(ceil(left / 60)))
    }

    /// `name` keeps the separate test states (`-PaceDataDir`) apart.
    @MainActor init(name: String) {
        account = name
        word = ThisDevice.word
    }

    private func query() -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
    }

    /// What the system's question says: the change, as a sentence's start
    /// ("Remove studio from your fleet"), or that a key is being kept.
    private func says(_ change: String?) -> String {
        guard let change, let first = change.first else {
            return "Keep the fleet key on this \(word)"
        }
        return first.uppercased() + String(change.dropFirst())
    }

    /// A context the person has just been checked on (Face ID, Touch ID
    /// or the passcode). Returns `(context, reused)`. When `freshAuth` is
    /// true or the user chose Ask Every Time, always prompts fresh and never
    /// caches or extends the Admin Unlock session.
    private func checkedContext(for change: String?, freshAuth: Bool) throws -> (LAContext, Bool) {
        let duration = AdminUnlockWindow.current.duration
        let allowReuse = !freshAuth && duration != nil
        if allowReuse, let duration {
            lock.lock()
            if let context, Date().timeIntervalSince(checked) < duration {
                lock.unlock()
                return (context, true)
            }
            lock.unlock()
        }
        let reason = says(change)
        let fresh = LAContext()
        fresh.localizedReason = reason
        var failure: Error?
        let done = DispatchSemaphore(value: 0)
        fresh.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason) { ok, error in
            if !ok { failure = error ?? LAError(.authenticationFailed) }
            done.signal()
        }
        done.wait()
        if let failure {
            let code = (failure as? LAError)?.code
            if code == .passcodeNotSet {
                throw ClientError.Unavailable(
                    title: "This \(word) has no passcode",
                    detail: "Set a passcode in the Settings app first: the fleet key is used only on a \(word) that has one.")
            }
            throw ClientError.Unavailable(
                title: "Face ID or the passcode is needed", detail: "Pace Remote checks it's you before changing your fleet. Nothing changed.")
        }
        if allowReuse {
            lock.lock()
            context = fresh
            checked = Date()
            let notify = onStateChanged
            lock.unlock()
            notify?(true)
        }
        return (fresh, false)
    }

    func load(to: String, freshAuth: Bool) throws -> Data? {
        guard holds() else { return nil }
        let (ctx, reused) = try checkedContext(for: to, freshAuth: freshAuth)
        var q = query()
        q[kSecReturnData as String] = true
        q[kSecUseAuthenticationContext as String] = ctx
        var out: CFTypeRef?
        var status = SecItemCopyMatching(q as CFDictionary, &out)
        // If a cached LAContext expired early inside Keychain, drop it and
        // prompt fresh once instead of failing the user's action. Passing
        // `freshAuth` (not `true`) lets Routine edits re-establish the Admin
        // Unlock session after `forget()` cleared the stale context.
        if status == errSecAuthFailed && reused {
            forget()
            let (freshCtx, _) = try checkedContext(for: to, freshAuth: freshAuth)
            q[kSecUseAuthenticationContext as String] = freshCtx
            out = nil
            status = SecItemCopyMatching(q as CFDictionary, &out)
        }
        switch status {
        case errSecSuccess:
            return out as? Data
        case errSecItemNotFound:
            return nil
        case errSecUserCanceled, errSecAuthFailed:
            forget()
            throw ClientError.Unavailable(
                title: "Face ID or the passcode is needed", detail: "The fleet key is used only after one of them. Nothing changed.")
        default:
            throw ClientError.Failed(message: "Couldn't read the fleet key from the Keychain (\(status)).")
        }
    }

    func save(pkcs8: Data) throws {
        // Authenticate BEFORE touching any existing Keychain item so canceling
        // Face ID / passcode never deletes a previously stored fleet key.
        var (ctx, reused) = try checkedContext(for: nil, freshAuth: false)
        var updateQuery = query()
        updateQuery[kSecUseAuthenticationContext as String] = ctx
        let attrs: [String: Any] = [kSecValueData as String: pkcs8]
        var status = SecItemUpdate(updateQuery as CFDictionary, attrs as CFDictionary)
        if status == errSecAuthFailed && reused {
            forget()
            (ctx, reused) = try checkedContext(for: nil, freshAuth: false)
            updateQuery[kSecUseAuthenticationContext as String] = ctx
            status = SecItemUpdate(updateQuery as CFDictionary, attrs as CFDictionary)
        }
        if status == errSecItemNotFound {
            var error: Unmanaged<CFError>?
            guard
                let access = SecAccessControlCreateWithFlags(
                    nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly, .userPresence, &error)
            else {
                throw ClientError.Failed(message: "Couldn't protect the fleet key on this \(word).")
            }
            var addQuery = query()
            addQuery[kSecValueData as String] = pkcs8
            addQuery[kSecAttrAccessControl as String] = access
            addQuery[kSecUseAuthenticationContext as String] = ctx
            status = SecItemAdd(addQuery as CFDictionary, nil)
            if status == errSecAuthFailed && reused {
                forget()
                (ctx, _) = try checkedContext(for: nil, freshAuth: false)
                addQuery[kSecUseAuthenticationContext as String] = ctx
                status = SecItemAdd(addQuery as CFDictionary, nil)
            }
        }
        guard status == errSecSuccess else {
            if status == errSecUserCanceled || status == errSecAuthFailed {
                forget()
                throw ClientError.Unavailable(
                    title: "Face ID or the passcode is needed",
                    detail: "The fleet key is kept only after one of them. Nothing changed.")
            }
            if status == errSecNotAvailable {
                throw ClientError.Unavailable(
                    title: "This \(word) has no passcode",
                    detail: "Set a passcode in the Settings app first: the fleet key is kept only on a \(word) that has one, and goes if the passcode is taken away.")
            }
            throw ClientError.Failed(message: "Couldn't keep the fleet key in the Keychain (\(status)).")
        }
    }

    /// Whether a key is kept, without asking the person.
    func holds() -> Bool {
        var q = query()
        let context = LAContext()
        context.interactionNotAllowed = true
        q[kSecUseAuthenticationContext as String] = context
        q[kSecReturnAttributes as String] = true
        let status = SecItemCopyMatching(q as CFDictionary, nil)
        // Present but needing the person: it is there.
        return status == errSecSuccess || status == errSecInteractionNotAllowed
    }

    func delete() {
        SecItemDelete(query() as CFDictionary)
        forget()
    }

    /// Whether this phone can keep the key at all: it has a passcode. Asks
    /// nothing of the person.
    func ready() throws {
        var error: NSError?
        if !LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: &error),
            error?.code == LAError.passcodeNotSet.rawValue
        {
            throw ClientError.Unavailable(
                title: "This \(word) has no passcode",
                detail: "Set a passcode in the Settings app first: the fleet key is kept only on a \(word) that has one.")
        }
    }

    /// Starts a foreground Admin Unlock session now: Face ID, Touch ID or
    /// the passcode, asked for unlocking. Does nothing under Ask Every
    /// Time. Blocks while the system asks.
    func unlock() throws {
        guard AdminUnlockWindow.current.duration != nil else { return }
        _ = try checkedContext(for: "Unlock changes to your fleet", freshAuth: false)
    }

    /// Immediately locks the active foreground Admin Unlock session.
    func forget() {
        lock.lock()
        let wasUnlocked = context != nil
        context?.invalidate()
        context = nil
        let notify = onStateChanged
        lock.unlock()
        if wasUnlocked {
            notify?(false)
        }
    }
}
