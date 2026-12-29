import PhotosUI
import QuickLook
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// One computer's files: its folders over SFTP, and downloads and uploads
/// that resume after a drop. The Rust core (`RemoteFiles`, the desktop's
/// own SFTP and transfer engine) does the work; this mirrors it for
/// SwiftUI.
@MainActor
final class FilesModel: ObservableObject {
    let member: String
    /// The computer as people named it, for every word here.
    let shown: String
    let port: UInt16
    private(set) var files: RemoteFiles?
    /// Each folder listed, by its path as asked.
    @Published private(set) var folders: [String: RemoteFolder] = [:]
    @Published private(set) var loading: Set<String> = []
    /// Why a folder could not be listed, by its path.
    @Published private(set) var problems: [String: String] = [:]
    @Published var showHidden = UserDefaults.standard.bool(forKey: "files.hidden") {
        didSet { UserDefaults.standard.set(showHidden, forKey: "files.hidden") }
    }
    @Published var stack: [String] = []
    @Published private(set) var home: String?
    @Published private(set) var homeProblem: String?
    /// The computer was taken out of the fleet: nothing here can work
    /// again, so no problem offers Try Again.
    @Published private(set) var removed = false
    @Published private(set) var transfers: [TransferInfo] = []
    @Published var notice: SessionNotice?
    @Published var problem: String?
    /// A file to look at (Quick Look), once it is here. Its copy goes when
    /// Quick Look closes.
    @Published var preview: URL? {
        didSet { if let old = oldValue, old != preview { discard(old) } }
    }
    /// Files to hand to the share sheet, once they are here. A copy made
    /// only to share goes when the sheet closes; a download stays.
    @Published var sharing: ShareItems? {
        didSet { if let old = oldValue, old.id != sharing?.id { old.urls.forEach(discard) } }
    }
    /// The folders of copies this screen made (a file looked at or shared,
    /// a file being uploaded), deleted when they are done with and, at the
    /// latest, when the screen closes.
    private var made: Set<URL> = []
    /// Each upload's folder of copies, deleted when it ends.
    private var uploading: [UInt64: Set<URL>] = [:]
    /// The largest file Quick Look fetches: past this, it is downloaded
    /// on purpose instead.
    static let lookLimit: UInt64 = 100 * 1024 * 1024
    /// Transfers started for Quick Look or Share: what to do when done.
    private var waiting: [UInt64: Waiting] = [:]
    /// Fetches for Quick Look and Share, which leave the strip when done.
    private var hidden: Set<UInt64> = []
    private var pending = false
    private var noticeClear: DispatchWorkItem?

    private enum Waiting {
        case look, share, save
    }

    /// Where downloads go: this app's Downloads folder, which the Files
    /// app shows under On My iPhone, Pace Remote.
    static var downloads: URL {
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        let dir = docs.appendingPathComponent("Downloads", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    /// A fresh folder in the caches for a file only looked at or shared.
    private func scratch(_ kind: String) -> URL {
        let dir = Self.scratchRoot(kind).appendingPathComponent(UUID().uuidString)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        made.insert(dir)
        return dir
    }

    private static func scratchRoot(_ kind: String) -> URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent(kind, isDirectory: true)
    }

    /// What a run of the app left behind, swept when it starts again:
    /// copies looked at, shared or sent, never anything in Downloads.
    static func sweepCopies() {
        let fm = FileManager.default
        for root in [scratchRoot("Preview"), scratchRoot("Share")] { try? fm.removeItem(at: root) }
        for item in (try? fm.contentsOfDirectory(at: fm.temporaryDirectory, includingPropertiesForKeys: nil)) ?? [] {
            try? fm.removeItem(at: item)
        }
    }

    /// Deletes the folder of copies `url` is in, if this screen made it.
    private func discard(_ url: URL) {
        let dir = url.deletingLastPathComponent()
        guard made.remove(dir) != nil else { return }
        try? FileManager.default.removeItem(at: dir)
    }

    deinit {
        for dir in made { try? FileManager.default.removeItem(at: dir) }
    }

    init(device: Device, member: String, port: UInt16, start: String? = nil) {
        self.member = member
        self.shown = device.shownName(name: member)
        self.port = port
        do {
            files = try device.openFiles(member: member, sshPort: port, listener: Changed { [weak self] in self?.changed() })
        } catch {
            // Not a computer of this fleet (a tab kept from another): no
            // try reaches it, so the tab offers Close.
            removed = true
            homeProblem = problemWords(error)
        }
        if let start { home = start }
        watchForRemoval()
    }

    /// Nothing runs on this tab's connection while it sits idle, so it asks
    /// the fleet's list every few seconds: a computer taken out of the
    /// fleet ends the tab at once, as a terminal's does.
    private func watchForRemoval() {
        guard let files else { return }
        Task { [weak self] in
            while true {
                try? await Task.sleep(for: .seconds(3))
                guard self != nil else { return }
                let words = await Task.detached { files.removedWords() }.value
                guard let self else { return }
                if let words {
                    self.removed = true
                    self.folders = [:]
                    self.homeProblem = words
                    return
                }
            }
        }
    }

    nonisolated private func changed() {
        Task { @MainActor in
            guard !self.pending else { return }
            self.pending = true
            try? await Task.sleep(for: .milliseconds(100))
            self.pending = false
            self.refreshTransfers()
        }
    }

    func start() {
        guard let files, home == nil else {
            if let home, folders[home] == nil { load(home) }
            return
        }
        Task {
            do {
                let path = try await Task.detached { try files.home() }.value
                home = path
                load(path)
            } catch {
                homeProblem = problemWords(error)
            }
        }
    }

    func retryHome() {
        homeProblem = nil
        start()
    }

    func load(_ path: String) {
        guard let files, !loading.contains(path) else { return }
        loading.insert(path)
        Task {
            do {
                let folder = try await Task.detached { try files.list(path: path) }.value
                folders[path] = folder
                problems[path] = nil
            } catch {
                problems[path] = problemWords(error)
            }
            loading.remove(path)
        }
    }

    /// A folder as the list says where it is, as the core words it for
    /// every platform: "Home › Documents", never `~`. Copy Path copies the
    /// whole path.
    func shown(_ path: String) -> String {
        shownFolder(path: path, home: home)
    }

    /// Transfers to show: a Quick Look or Share fetch only while it runs.
    var listed: [TransferInfo] {
        transfers.filter { !(hidden.contains($0.id) && $0.phase == .done) }
    }

    func entries(of path: String) -> [RemoteEntry] {
        (folders[path]?.entries ?? []).filter { showHidden || !$0.hidden }
    }

    private func refreshTransfers() {
        guard let files else { return }
        transfers = files.transfers()
        BackgroundTransfers.shared.report(self, transfers)
        for t in transfers {
            guard let what = waiting[t.id] else { continue }
            switch t.phase {
            case .done:
                waiting[t.id] = nil
                guard let saved = t.saved.map(URL.init(fileURLWithPath:)) else { continue }
                switch what {
                case .look: preview = saved
                case .share: sharing = ShareItems(urls: [saved])
                case .save:
                    show(SessionNotice(
                        text: savedHereWords(name: t.title, device: ThisDevice.word),
                        detail: "In the Files app: On My \(UIDevice.current.userInterfaceIdiom == .pad ? "iPad" : "iPhone") › Pace Remote › Downloads.",
                        action: "Share"))
                    lastSaved = saved
                }
            case .failed, .canceled:
                waiting[t.id] = nil
            default: break
            }
        }
        // An upload's copies, once it is over (a failed one keeps them, for
        // Retry, until the screen closes).
        for t in transfers where !t.download && (t.phase == .done || t.phase == .canceled) {
            for dir in uploading.removeValue(forKey: t.id) ?? [] where made.remove(dir) != nil {
                try? FileManager.default.removeItem(at: dir)
            }
        }
        for dir in files.touched() where folders[dir] != nil { load(dir) }
    }

    private var lastSaved: URL?

    func performNoticeAction() {
        if let lastSaved { sharing = ShareItems(urls: [lastSaved]) }
        notice = nil
    }

    private func show(_ notice: SessionNotice) {
        noticeClear?.cancel()
        self.notice = notice
        // How long it stays is the shared core's, from its words (`noticeMs`).
        let ms = noticeMs(title: notice.text, detail: notice.detail ?? "")
        let clear = DispatchWorkItem { [weak self] in self?.notice = nil }
        noticeClear = clear
        DispatchQueue.main.asyncAfter(deadline: .now() + Double(ms) / 1000, execute: clear)
    }

    /// Quick Look: the file comes to the caches, then shows. A file past
    /// [`lookLimit`] is not fetched just to be looked at.
    func look(_ entry: RemoteEntry) {
        guard let files else { return }
        guard entry.size <= Self.lookLimit else {
            show(SessionNotice(
                text: "\(entry.shown) is \(sizeWords(bytes: entry.size))",
                detail: filesWords(host: shown).tooLarge,
                action: nil))
            return
        }
        let id = files.download(paths: [entry.path], folder: scratch("Preview").path)
        waiting[id] = .look
        hidden.insert(id)
        refreshTransfers()
    }

    func download(_ entries: [RemoteEntry]) {
        guard let files, !entries.isEmpty else { return }
        let id = files.download(paths: entries.map(\.path), folder: Self.downloads.path)
        waiting[id] = .save
        refreshTransfers()
    }

    func share(_ entry: RemoteEntry) {
        guard let files else { return }
        let id = files.download(paths: [entry.path], folder: scratch("Share").path)
        waiting[id] = .share
        hidden.insert(id)
        refreshTransfers()
    }

    func upload(_ urls: [URL], to dir: String) {
        guard let files, !urls.isEmpty else { return }
        let copies = Set(urls.map { $0.deletingLastPathComponent() })
        made.formUnion(copies)
        let id = files.upload(paths: urls.map(\.path), to: dir)
        uploading[id] = copies
        refreshTransfers()
    }

    func cancel(_ id: UInt64) { files?.cancel(id: id) }
    func retry(_ id: UInt64) { files?.retry(id: id) }
    func answer(_ id: UInt64, _ choice: ClashChoice, all: Bool) { files?.answer(id: id, choice: choice, all: all) }
    func clearFinished() {
        files?.clearFinished()
        refreshTransfers()
    }

    func saved(_ t: TransferInfo) -> URL? { t.saved.map(URL.init(fileURLWithPath:)) }

    /// What the question before a delete says, for `then` to ask it: for
    /// a folder, how much goes with it.
    func deleteWords(_ entry: RemoteEntry, then: @escaping (String) -> Void) {
        guard entry.kind == .folder else {
            then(filesWords(host: shown).deleteDetail)
            return
        }
        guard let files else { return }
        let path = entry.path
        Task {
            let words = await Task.detached { files.folderHolds(path: path) }.value
            then(words)
        }
    }

    /// Runs a change (a new folder, a rename, a delete), then lists the
    /// folder again.
    func change(_ dir: String, _ doing: @escaping @Sendable (RemoteFiles) throws -> Void) {
        guard let files else { return }
        Task {
            do {
                try await Task.detached { try doing(files) }.value
            } catch {
                problem = AppModel.describe(error)
            }
            load(dir)
        }
    }

    func close() {
        BackgroundTransfers.shared.report(self, [])
        files?.close()
        for dir in made { try? FileManager.default.removeItem(at: dir) }
        made.removeAll()
    }
}

struct ShareItems: Identifiable {
    let id = UUID()
    let urls: [URL]
}

/// A computer's files (brand/README.md, "Terminal and File List", as the
/// phone has it): a folder's list, folders first, each with its size and
/// when it changed; a tap opens a folder or shows a file (Quick Look),
/// and each row's menu downloads it to the phone, shares it, renames or
/// deletes it. + uploads from Files or Photos; the Transfers strip at the
/// bottom shows what is moving.
struct FilesScreen: View {
    @StateObject private var model: FilesModel
    let terminal: ((String) -> Void)?
    let dismiss: () -> Void

    /// A file list the window keeps open (`Workspace`), which closes it.
    init(model: FilesModel, terminal: ((String) -> Void)?, dismiss: @escaping () -> Void) {
        _model = StateObject(wrappedValue: model)
        self.terminal = terminal
        self.dismiss = dismiss
    }

    private var w: FilesWords { filesWords(host: model.shown) }

    var body: some View {
        NavigationStack(path: $model.stack) {
            Group {
                if let home = model.home {
                    FolderView(model: model, path: home, terminal: terminal, done: close)
                } else if let problem = model.homeProblem {
                    ScrollView {
                        FilesProblem(text: problem, retry: model.removed ? nil : { model.retryHome() }, close: close)
                            .padding(Kit.tabBody)
                    }
                    .navigationTitle(w.title)
                    .navigationBarTitleDisplayMode(.inline)
                } else {
                    LoadingLine(text: w.opening)
                        .padding(Kit.tabBody)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                    .navigationTitle(w.title)
                    .navigationBarTitleDisplayMode(.inline)
                }
            }
            .navigationDestination(for: String.self) { path in
                FolderView(model: model, path: path, terminal: terminal, done: close)
            }
            // No Done: the files are a tab, which its own close mark puts
            // away; Done here closed it and jumped to another tab.
            .background(Kit.background)
            .kitSheetBar()
        }
        .safeAreaInset(edge: .bottom) {
            TransfersStrip(model: model)
        }
        .quickLookPreview($model.preview)
        .sheet(item: $model.sharing) { items in ShareSheet(items: items.urls).ignoresSafeArea() }
        .alert(w.problem, isPresented: Binding(get: { model.problem != nil }, set: { if !$0 { model.problem = nil } })) {
            Button("Close") { model.problem = nil }
        } message: {
            Text(model.problem ?? "")
        }
        .onAppear { model.start() }
    }

    private func close() {
        dismiss()
    }
}

/// One folder's list.
private struct FolderView: View {
    @ObservedObject var model: FilesModel
    let path: String
    let terminal: ((String) -> Void)?
    /// Closes the computer's files, from any folder.
    let done: () -> Void
    @State private var pickingFiles = false
    @State private var pickingPhotos = false
    @State private var photos: [PhotosPickerItem] = []
    @State private var naming: Naming?
    @State private var name = ""
    @State private var deleting: RemoteEntry?
    @State private var deleteWords = ""
    private var w: FilesWords { filesWords(host: model.shown) }

    private enum Naming: Identifiable {
        case newFolder
        case rename(RemoteEntry)
        var id: String {
            switch self {
            case .newFolder: return "new"
            case let .rename(e): return e.path
            }
        }
    }

    private var title: String {
        if path == model.home { return "Home" }
        let last = path.split(separator: "/").last.map(String.init) ?? "/"
        return shownPath(path: last)
    }

    var body: some View {
        List {
            Section {
                // Where it is, below Home: at Home the title says it.
                if path != model.home {
                    Text(verbatim: model.shown(path))
                        .kit(.small).foregroundStyle(Kit.muted)
                        .lineLimit(2).truncationMode(.head)
                        .textSelection(.enabled)
                        .listRowBackground(Kit.background)
                        .listRowSeparator(.hidden)
                }
                if let problem = model.problems[path] {
                    FilesProblem(text: problem, retry: model.removed ? nil : { model.load(path) }, close: done)
                        .listRowBackground(Kit.background)
                        .listRowSeparator(.hidden)
                }
                if let folder = model.folders[path] {
                    let entries = model.entries(of: path)
                    if entries.isEmpty {
                        let empty = folderEmpty(filtered: false, any: !folder.entries.isEmpty, phone: true)
                        VStack(alignment: .leading, spacing: Kit.s2) {
                            Text(empty[0]).kit(.label).foregroundStyle(Kit.text)
                            Text(empty[1]).kit(.small).foregroundStyle(Kit.muted)
                        }
                        .listRowBackground(Kit.background)
                        .listRowSeparator(.hidden)
                    }
                    ForEach(entries, id: \.path) { entry in row(entry) }
                    if let note = folder.note {
                        Text(note).kit(.small).foregroundStyle(Kit.muted).listRowBackground(Kit.background)
                    }
                } else if model.loading.contains(path) {
                    LoadingLine(text: w.reading)
                        .listRowBackground(Kit.background)
                        .listRowSeparator(.hidden)
                }
            }
            // A tab's 12 at each side (brand/README.md, "Spacing").
            .listRowInsets(EdgeInsets(top: Kit.s4, leading: Kit.tabBody, bottom: Kit.s4, trailing: Kit.tabBody))
        }
        .listStyle(.plain)
        .safeAreaInset(edge: .top) {
            if let notice = model.notice {
                Notice(
                    text: notice.text, detail: notice.detail,
                    action: notice.action.map { name in (name, { model.performNoticeAction() }) }
                )
                .padding(.horizontal, Kit.s16)
                .padding(.top, Kit.s8)
                .transition(Motion.arrive)
            }
        }
        .animation(Motion.animation(.enter), value: model.notice)
        .scrollContentBackground(.hidden)
        .background(Kit.background)
        .refreshable { model.load(path) }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Button { pickingFiles = true } label: { Label(w.uploadFiles, systemImage: "doc") }
                    Button { pickingPhotos = true } label: { Label(w.uploadPhotos, systemImage: "photo.on.rectangle") }
                    Divider()
                    Button {
                        name = ""
                        naming = .newFolder
                    } label: { Label(w.newFolder, systemImage: "folder.badge.plus") }
                } label: {
                    Image(systemName: "plus")
                }
                .accessibilityLabel(w.add)
            }
            .kitFlat()
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Toggle(isOn: $model.showHidden) { Label(w.showHidden, systemImage: "eye") }
                    Button { model.load(path) } label: { Label(w.refresh, systemImage: "arrow.clockwise") }
                    Button { UIPasteboard.general.string = pathToCopy(path: path) } label: { Label(w.copyPath, systemImage: "doc.on.doc") }
                    if let terminal {
                        Button { terminal(path) } label: { Label(w.openTerminal, systemImage: "terminal") }
                    }
                } label: {
                    Image(systemName: "ellipsis")
                }
                .accessibilityLabel(w.moreFolder)
            }
            .kitFlat()
        }
        .onAppear { if model.folders[path] == nil { model.load(path) } }
        .fileImporter(isPresented: $pickingFiles, allowedContentTypes: [.item, .folder], allowsMultipleSelection: true) { result in
            if case let .success(urls) = result { model.upload(copies(of: urls), to: path) }
        }
        .photosPicker(isPresented: $pickingPhotos, selection: $photos, matching: .any(of: [.images, .videos]))
        .onChange(of: photos) { _, items in
            guard !items.isEmpty else { return }
            photos = []
            Task { model.upload(await copies(of: items), to: path) }
        }
        .alert(namingTitle, isPresented: Binding(get: { naming != nil }, set: { if !$0 { naming = nil } })) {
            TextField(w.name, text: $name)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            Button("Cancel", role: .cancel) { naming = nil }
            Button(namingButton) { commitName() }
        }
        .confirmationDialog(
            deleting.map { deleteQuestion(shown: [$0.shown]) } ?? "",
            isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }), titleVisibility: .visible
        ) {
            Button(w.delete, role: .destructive) {
                guard let e = deleting else { return }
                deleting = nil
                let folder = e.kind == .folder
                model.change(path) { try $0.delete(path: e.path, folder: folder) }
            }
            Button("Cancel", role: .cancel) { deleting = nil }
        } message: {
            Text(deleteWords)
        }
    }

    private var namingTitle: String {
        if case .rename = naming { return w.renameTitle }
        return w.newFolderTitle
    }

    private var namingButton: String {
        if case .rename = naming { return w.renameTitle }
        return w.makeFolder
    }

    private func commitName() {
        guard let what = naming else { return }
        naming = nil
        let n = name
        switch what {
        case .newFolder: model.change(path) { try $0.makeFolder(dir: path, name: n) }
        case let .rename(e): model.change(path) { try $0.rename(path: e.path, name: n) }
        }
    }

    @ViewBuilder private func row(_ entry: RemoteEntry) -> some View {
        Group {
            if entry.kind == .folder {
                NavigationLink(value: entry.path) { FileRow(entry: entry) }
            } else {
                // A tap looks; Download is in sight beside it, never only
                // on a long press.
                HStack(spacing: Kit.s4) {
                    Button { model.look(entry) } label: { FileRow(entry: entry) }
                        .buttonStyle(PressStyle())
                    Button { model.download([entry]) } label: {
                        Image(systemName: "arrow.down.circle")
                            .font(.system(size: Kit.iconTouch))
                            .foregroundStyle(Kit.muted)
                            .frame(width: Kit.control, height: Kit.control)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(PressStyle())
                    .accessibilityLabel("\(w.download) \(entry.shown)")
                }
            }
        }
        .listRowBackground(Kit.background)
        .listRowSeparatorTint(Kit.border)
        .contextMenu {
            if entry.kind != .folder {
                Button { model.look(entry) } label: { Label(w.quickLook, systemImage: "eye") }
            }
            Button { model.download([entry]) } label: { Label(w.download, systemImage: "arrow.down.circle") }
            if entry.kind != .folder {
                Button { model.share(entry) } label: { Label(w.share, systemImage: "square.and.arrow.up") }
            }
            Button {
                name = entry.name
                naming = .rename(entry)
            } label: { Label(w.rename, systemImage: "pencil") }
            Button { UIPasteboard.general.string = pathToCopy(path: entry.path) } label: { Label(w.copyPath, systemImage: "doc.on.doc") }
            if entry.kind == .folder, let terminal {
                Button { terminal(entry.path) } label: { Label(w.openTerminalHere, systemImage: "terminal") }
            }
            Divider()
            Button(role: .destructive) {
                // A folder is counted first, so the question says what goes.
                model.deleteWords(entry) { words in
                    deleteWords = words
                    deleting = entry
                }
            } label: { Label(deleteRow(shown: [entry.shown]), systemImage: "trash") }
        }
        .swipeActions(edge: .trailing) {
            Button { model.download([entry]) } label: { Label(w.download, systemImage: "arrow.down.circle") }
                .tint(Color.accentColor)
        }
    }
}

private struct FileRow: View {
    let entry: RemoteEntry

    var body: some View {
        HStack(spacing: Kit.s12) {
            Image(systemName: icon)
                .font(.system(size: Kit.iconTouch))
                .foregroundStyle(entry.kind == .folder ? Kit.text : Kit.muted)
                .frame(width: Kit.s24)
            VStack(alignment: .leading, spacing: Kit.s2) {
                Text(verbatim: entry.shown).kit(.body).foregroundStyle(entry.hidden ? Kit.muted : Kit.text)
                    .lineLimit(1).truncationMode(.middle)
                Text(entry.details).kit(.small).foregroundStyle(Kit.muted).lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .frame(minHeight: Kit.control)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }

    private var icon: String {
        switch entry.kind {
        case .folder: return "folder"
        case .link: return "arrow.turn.up.right"
        case .other: return "questionmark.square.dashed"
        case .file: return "doc"
        }
    }
}

/// Why a folder could not be listed: what happened, what to do, and Try
/// Again where trying again can help.
private struct FilesProblem: View {
    let text: String
    /// Try Again, when it may help; else Close, as nothing here reaches
    /// the computer.
    let retry: (() -> Void)?
    let close: () -> Void

    var body: some View {
        // The core's title and its sentence, on two lines.
        let parts = text.components(separatedBy: "\n")
        KitBanner(lamp: .failed) {
            Text(parts[0]).kit(.label).foregroundStyle(Kit.text)
            if parts.count > 1 {
                sentence(parts[1...].joined(separator: " ")).kit(.small).foregroundStyle(Kit.muted)
            }
        } button: {
            if let retry {
                Button("Try Again", action: retry).kitButton(.secondary)
            } else {
                Button("Close", action: close).kitButton(.secondary)
            }
        }
    }
}

/// A failure in the words the core gave it: its title, a line break, and
/// what to do.
private func problemWords(_ error: Error) -> String {
    if case let ClientError.Unavailable(title, detail) = error { return "\(title)\n\(detail)" }
    return AppModel.describe(error)
}

/// Transfers, docked at the bottom while any are listed: each with its
/// progress, speed and what happened, Cancel while it runs, Retry when it
/// failed, Share for a finished download.
private struct TransfersStrip: View {
    @ObservedObject var model: FilesModel
    @State private var unfolded = true

    private var shown: [TransferInfo] { model.listed }
    private var w: FilesWords { filesWords(host: "") }

    var body: some View {
        if !shown.isEmpty {
            VStack(alignment: .leading, spacing: Kit.s8) {
                HStack(spacing: Kit.s8) {
                    Text(w.transfers).kit(.label).foregroundStyle(Kit.text)
                    Text(summary).kit(.small).foregroundStyle(Kit.muted).lineLimit(1)
                    Spacer()
                    if shown.contains(where: { [.done, .failed, .canceled].contains($0.phase) }) {
                        // Its words whole: the count beside them gives way first.
                        Button(w.clearFinished) { model.clearFinished() }.kitButton(.quiet).layoutPriority(1)
                    }
                    Button {
                        unfolded.toggle()
                    } label: {
                        Image(systemName: unfolded ? "chevron.down" : "chevron.up")
                    }
                    .buttonStyle(IconButtonStyle())
                    .accessibilityLabel(unfolded ? w.foldTransfers : w.unfoldTransfers)
                }
                if unfolded {
                    ForEach(shown.suffix(4), id: \.id) { t in TransferRow(model: model, t: t) }
                }
            }
            .padding(.horizontal, Kit.tabBody)
            .padding(.vertical, Kit.s8)
            .background(Kit.surface)
            .overlay(alignment: .top) { Rectangle().fill(Kit.border).frame(height: Kit.border1) }
            .alert(
                clashTitle, isPresented: Binding(get: { asking != nil }, set: { _ in })
            ) {
                if let t = asking, let c = t.clash {
                    if !c.mismatch { Button(w.replace) { model.answer(t.id, .replace, all: c.count > 1) } }
                    Button(w.keepBoth) { model.answer(t.id, .keepBoth, all: c.count > 1) }
                    Button(w.skip, role: .cancel) { model.answer(t.id, .skip, all: c.count > 1) }
                }
            } message: {
                if let c = asking?.clash { Text(clashWords(clash: c, home: model.home)[1]) }
            }
        }
    }

    private var asking: TransferInfo? { model.transfers.first { $0.clash != nil } }
    private var clashTitle: String { asking?.clash.map { clashWords(clash: $0, home: model.home)[0] } ?? "" }

    private var summary: String {
        transfersSummary(moving: UInt32(shown.filter { ![.done, .failed, .canceled].contains($0.phase) }.count))
    }
}

private struct TransferRow: View {
    @ObservedObject var model: FilesModel
    let t: TransferInfo

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.s4) {
            HStack(spacing: Kit.s8) {
                Image(systemName: t.download ? "arrow.down" : "arrow.up").foregroundStyle(Kit.muted)
                    .accessibilityLabel(t.download ? "Download" : "Upload")
                Text(verbatim: t.title).kit(.label).foregroundStyle(Kit.text).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: Kit.s8)
                action
            }
            if [.moving, .preparing, .reconnecting, .waiting, .asking].contains(t.phase) {
                ProgressView(value: t.total > 0 ? Double(t.bytes) / Double(t.total) : 0)
                    .tint(t.phase == .reconnecting ? Kit.warning : Color.accentColor)
            }
            sentence(t.line).kit(.small).foregroundStyle(t.phase == .failed ? Kit.dangerText : Kit.muted)
                .fixedSize(horizontal: false, vertical: true)
            ForEach(t.notes, id: \.self) { note in
                sentence(note).kit(.small).foregroundStyle(Kit.muted)
            }
        }
        .accessibilityElement(children: .contain)
    }

    @ViewBuilder private var action: some View {
        switch t.phase {
        case .failed, .canceled:
            Button("Try Again") { model.retry(t.id) }.kitButton(.secondary)
        case .done:
            if t.download, let url = model.saved(t) {
                Button("Share") { model.sharing = ShareItems(urls: [url]) }.kitButton(.secondary)
            }
        default:
            Button("Cancel") { model.cancel(t.id) }.kitButton(.quiet)
        }
    }
}

/// The system's share sheet: Save to Files, AirDrop, another app.
struct ShareSheet: UIViewControllerRepresentable {
    let items: [URL]

    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: items, applicationActivities: nil)
    }

    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
