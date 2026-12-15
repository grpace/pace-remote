import SwiftUI

/// Settings, Acknowledgements: THIRD_PARTY_NOTICES.md, which
/// scripts/build-apple.sh puts in the app's bundle, shown as it is written:
/// its headings as headings, each license's text as paragraphs that wrap at
/// the screen's width, and the Markdown of its sentences (links, code, bold)
/// left out.
struct AcknowledgementsView: View {
    @State private var blocks: [NoticeBlock]?
    @Environment(\.dockInset) private var dockInset

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                if let blocks {
                    if blocks.isEmpty {
                        Text("This build carries no notices file.").kit(.body).foregroundStyle(Kit.muted)
                    }
                    ForEach(blocks) { block in
                        NoticeText(block: block)
                    }
                } else {
                    LoadingLine(text: "Reading the notices…")
                }
            }
            .textSelection(.enabled)
            .kitPage()
        }
        .contentMargins(.bottom, dockInset, for: .scrollContent)
        .contentMargins(.bottom, dockInset, for: .scrollIndicators)
        .background(Kit.background.ignoresSafeArea())
        .kitSheetBar()
        .toolbar(.visible, for: .navigationBar)
        .navigationTitle("Acknowledgements")
        .navigationBarTitleDisplayMode(.inline)
        .task {
            let read = await Task.detached(priority: .userInitiated) { NoticeBlock.read() }.value
            blocks = read
        }
    }
}

private struct NoticeText: View {
    let block: NoticeBlock

    var body: some View {
        let (style, top): (TypeStyle, CGFloat) = switch block.kind {
        case .title: (.title, Kit.s4)
        case .section: (.title, Kit.s32)
        case .heading: (.heading, Kit.s24)
        case .text: (.body, Kit.s12)
        case .item: (.small, Kit.s4)
        case .license: (.small, Kit.s12)
        }
        let heading = block.kind == .title || block.kind == .section || block.kind == .heading
        Text(block.text).kit(style)
            .foregroundStyle(block.kind == .license ? Kit.muted : Kit.text)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, top)
            .accessibilityAddTraits(heading ? .isHeader : [])
    }
}

struct NoticeBlock: Identifiable {
    enum Kind { case title, section, heading, text, item, license }

    let id: Int
    let kind: Kind
    var text: String

    /// The bundle's notices, in blocks; none when the build carries no file.
    static func read() -> [NoticeBlock] {
        guard let url = Bundle.main.url(forResource: "THIRD_PARTY_NOTICES", withExtension: "md"),
              let text = try? String(contentsOf: url, encoding: .utf8)
        else { return [] }
        var blocks: [NoticeBlock] = []
        var paragraph: [String] = []
        var license: [String]?
        var comment = false
        func add(_ kind: Kind, _ text: String) {
            blocks.append(NoticeBlock(id: blocks.count, kind: kind, text: text))
        }
        func endParagraph() {
            if !paragraph.isEmpty { add(.text, paragraph.map(plain).joined(separator: " ")) }
            paragraph.removeAll()
        }
        for sub in text.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = String(sub)
            if var fenced = license {
                if line.hasPrefix("~~~") {
                    add(.license, reflow(fenced))
                    license = nil
                } else {
                    fenced.append(line)
                    license = fenced
                }
            } else if comment {
                if line.hasSuffix("-->") { comment = false }
            } else if line.hasPrefix("<!--") {
                comment = !line.hasSuffix("-->")
            } else if line.hasPrefix("~~~") {
                endParagraph()
                license = []
            } else if line.hasPrefix("### ") {
                endParagraph()
                add(.heading, plain(String(line.dropFirst(4))))
            } else if line.hasPrefix("## ") {
                endParagraph()
                add(.section, plain(String(line.dropFirst(3))))
            } else if line.hasPrefix("# ") {
                endParagraph()
                add(.title, plain(String(line.dropFirst(2))))
            } else if line.trimmingCharacters(in: .whitespaces).isEmpty {
                endParagraph()
            } else if line.hasPrefix("- ") {
                // A list's items, one to a line, and the lines that carry one on.
                endParagraph()
                add(.item, "• " + plain(String(line.dropFirst(2))))
            } else if line.hasPrefix("  "), paragraph.isEmpty, blocks.last?.kind == .item {
                blocks[blocks.count - 1].text += " " + plain(line.trimmingCharacters(in: .whitespaces))
            } else {
                paragraph.append(line.trimmingCharacters(in: .whitespaces))
            }
        }
        endParagraph()
        return blocks
    }

    /// A license's text, written to be read at 70 or 80 columns, as
    /// paragraphs that wrap at the screen's width instead.
    private static func reflow(_ lines: [String]) -> String {
        var paragraphs: [String] = []
        var current: [String] = []
        for line in lines {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.isEmpty {
                if !current.isEmpty { paragraphs.append(current.joined(separator: " ")) }
                current.removeAll()
            } else {
                current.append(trimmed)
            }
        }
        if !current.isEmpty { paragraphs.append(current.joined(separator: " ")) }
        return paragraphs.joined(separator: "\n\n")
    }

    private static let link = try! Regex(#"\[([^\]]+)\]\([^)]*\)"#)

    /// Markdown's marks out of a sentence: links keep their words.
    private static func plain(_ line: String) -> String {
        line.replacing(link) { match in match.output[1].substring.map(String.init) ?? "" }
            .replacingOccurrences(of: "**", with: "")
            .replacingOccurrences(of: "`", with: "")
    }
}
