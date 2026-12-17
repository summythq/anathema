import AppKit
import SwiftUI
import AnathemaKit

// MARK: window frame (DESIGN.md 2.7)

/// Paper, 2 px ink border, a solid ink shadow 4 right and 4 down. The caption is hidden from VoiceOver because the
/// sidebar already says it.
public struct WindowPanel<Content: View>: View {
    var title: String
    @ViewBuilder var content: Content

    public init(title: String, @ViewBuilder content: () -> Content) { self.title = title; self.content = content() }

    public var body: some View {
        VStack(spacing: 0) {
            TitleBar(title: title)
            content
        }
        .background(Theme.paper)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.border))
        .background(Rectangle().fill(Theme.ink).offset(x: Theme.drop, y: Theme.drop))
        .accessibilityElement(children: .contain)
    }
}

/// 35 high with a 2 line under it. Six 1 pt rules, 3 apart (21 tall), run from 6 in on the left to 6 in on the right
/// and stop at the caption plate, which has 13 of padding on both sides.
public struct TitleBar: View {
    var title: String

    public init(title: String) { self.title = title }

    public var body: some View {
        ZStack {
            Canvas { ctx, size in
                for i in 0..<6 {
                    ctx.fill(Path(CGRect(x: 6, y: 6 + CGFloat(i) * 4, width: size.width - 12, height: 1)), with: .color(Theme.ink))
                }
            }
            .frame(height: 33)
            Text(title).sys(.caption, bold: true)
                .padding(.horizontal, 13)
                .background(Theme.paper)
        }
        .frame(height: 33)
        .background(Theme.paper)
        .padding(.bottom, Theme.border)
        .overlay(alignment: .bottom) { Rectangle().fill(Theme.ink).frame(height: Theme.border) }
        .accessibilityHidden(true)
    }
}

/// A hairline: one device pixel at every display scale, never 1.25 or 0.67.
public struct Rule: View {
    @Environment(\.lineColor) private var line
    @Environment(\.displayScale) private var scale

    public init() {}

    public var body: some View { Rectangle().fill(line).frame(height: 1 / max(1, scale)) }
}

// MARK: focus ring (DESIGN.md 2.5)

/// The keyboard focus ring: 2 px red, `gap` outside the edge it surrounds, never covered.
public struct FocusRing: View {
    var cornerRadius: CGFloat
    var gap: CGFloat = 3

    public init(cornerRadius: CGFloat, gap: CGFloat = 3) { self.cornerRadius = cornerRadius; self.gap = gap }

    public var body: some View {
        RoundedRectangle(cornerRadius: cornerRadius + gap + 2)
            .strokeBorder(Theme.red, lineWidth: 2)
            .padding(-(gap + 2))
            .allowsHitTesting(false)
    }
}

// MARK: buttons (DESIGN.md 5.1)

public enum ButtonKind { case plain, primary, danger }

public struct SysButtonStyle: ButtonStyle {
    var kind: ButtonKind = .plain
    var focused = false

    public init(kind: ButtonKind = .plain, focused: Bool = false) { self.kind = kind; self.focused = focused }
    public init(isDefault: Bool) { self.kind = isDefault ? .primary : .plain }

    public func makeBody(configuration: Configuration) -> some View {
        SysButtonFace(configuration: configuration, kind: kind, focused: focused)
    }
}

private struct SysButtonFace: View {
    let configuration: ButtonStyleConfiguration
    let kind: ButtonKind
    let focused: Bool
    @Environment(\.isEnabled) private var enabled
    @Environment(\.lineColor) private var line
    @State private var hovering = false

    var body: some View {
        let pressed = configuration.isPressed && enabled
        let danger = kind == .danger
        let ring = kind != .plain
        let fill: Color = !enabled ? Theme.pale : pressed ? Theme.ink : hovering ? (danger ? Theme.redDark : Theme.pale) : (danger ? Theme.red : Theme.paper)
        let text: Color = !enabled ? Theme.muted : pressed ? Theme.paper : (danger ? Theme.onRed : Theme.ink)
        let border = enabled ? Theme.ink : line
        configuration.label
            .font(AppFonts.sys(SysStyle.button.size, bold: true))
            .lineLimit(1)
            .foregroundColor(text)
            .padding(.leading, 16).padding(.trailing, 16).padding(.top, 6).padding(.bottom, 8)
            .frame(minWidth: ring ? 104 : 78, minHeight: 38)
            .fixedSize(horizontal: true, vertical: false)
            .background(RoundedRectangle(cornerRadius: 10).fill(fill))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(border, lineWidth: Theme.border))
            .background {
                // The ring: a 2 px paper gap, then a 3 px border at radius 15 (5 outside the button).
                if ring { RoundedRectangle(cornerRadius: 15).strokeBorder(border, lineWidth: 3).padding(-5) }
            }
            .overlay { if focused { FocusRing(cornerRadius: ring ? 15 : 10, gap: 3).padding(ring ? -5 : 0) } }
            .contentShape(Rectangle())
            .onHover { hovering = $0 }
    }
}

/// `returnKey` makes Return trigger it, `escapeKey` makes Escape trigger it (only Back, and never where leaving is
/// not safe). A primary or danger button has the ring.
public struct SysButton: View {
    var title: String
    var kind: ButtonKind = .plain
    var returnKey = false
    var escapeKey = false
    var action: () -> Void
    @FocusState private var focused: Bool

    public init(title: String, kind: ButtonKind = .plain, returnKey: Bool = false, escapeKey: Bool = false, action: @escaping () -> Void) {
        self.title = title; self.kind = kind; self.returnKey = returnKey; self.escapeKey = escapeKey; self.action = action
    }

    /// `isDefault` is primary and also makes Return trigger it.
    public init(title: String, isDefault: Bool, action: @escaping () -> Void) {
        self.init(title: title, kind: isDefault ? .primary : .plain, returnKey: isDefault, action: action)
    }

    /// `isCancel` makes Escape trigger it.
    public init(title: String, isDefault: Bool = false, isCancel: Bool, action: @escaping () -> Void) {
        self.init(title: title, kind: isDefault ? .primary : .plain, returnKey: isDefault, escapeKey: isCancel, action: action)
    }

    public var body: some View {
        Group {
            if returnKey {
                button.keyboardShortcut(.defaultAction)
            } else if escapeKey {
                button.keyboardShortcut(.cancelAction)
            } else {
                button
            }
        }
    }

    private var button: some View {
        Button(action: action) { Text(title) }
            .buttonStyle(SysButtonStyle(kind: kind, focused: focused))
            .focused($focused)
            .focusEffectDisabled()
            .accessibilityLabel(title)
    }
}

// MARK: link (DESIGN.md 5.2)

public struct LinkStyle: ButtonStyle {
    var focused = false

    public init(focused: Bool = false) { self.focused = focused }

    public func makeBody(configuration: Configuration) -> some View {
        LinkFace(configuration: configuration, focused: focused)
    }
}

private struct LinkFace: View {
    let configuration: ButtonStyleConfiguration
    let focused: Bool
    @Environment(\.isEnabled) private var enabled
    @State private var hovering = false

    var body: some View {
        let pressed = configuration.isPressed
        let color: Color = !enabled ? Theme.muted : pressed ? Theme.red : (hovering ? Theme.ink : Theme.ink2)
        configuration.label
            .font(AppFonts.sys(SysStyle.label.size))
            .underline()
            .foregroundColor(color)
            .padding(.horizontal, 4).padding(.vertical, 2)
            .frame(minHeight: 28)
            .overlay { if focused { FocusRing(cornerRadius: 0, gap: 1) } }
            .contentShape(Rectangle())
            .onHover { hovering = $0 }
    }
}

public struct SysLink: View {
    var title: String
    var action: () -> Void
    @FocusState private var focused: Bool

    public init(title: String, action: @escaping () -> Void) { self.title = title; self.action = action }

    public var body: some View {
        Button(action: action) { Text(title) }
            .buttonStyle(LinkStyle(focused: focused))
            .focused($focused)
            .focusEffectDisabled()
            .accessibilityLabel(title)
            .accessibilityAddTraits(.isLink)
    }
}

// MARK: notice (DESIGN.md 5.3)

public enum NoticeKind { case warning, note }

/// A 4 px bar, 12 of space, then the text. No icons, no stripes, no boxes.
public struct Notice<Content: View>: View {
    var kind: NoticeKind = .warning
    @ViewBuilder var content: Content

    public init(kind: NoticeKind = .warning, @ViewBuilder content: () -> Content) { self.kind = kind; self.content = content() }

    public var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Rectangle().fill(kind == .warning ? Theme.red : Theme.ink).frame(width: 4)
            VStack(alignment: .leading, spacing: 4) { content }
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }
}

extension Notice where Content == Text {
    public init(_ text: String, kind: NoticeKind = .warning) {
        self.init(kind: kind) { Text(text).font(AppFonts.serif(VoiceStyle.body.size)).foregroundColor(Theme.ink2) }
    }
}

/// A warning `Notice`, under the name apps/companion uses.
public struct HazardBox<Content: View>: View {
    @ViewBuilder var content: Content

    public init(@ViewBuilder content: () -> Content) { self.content = content() }

    public var body: some View { Notice(kind: .warning) { content } }
}

// MARK: verdict chip (DESIGN.md 5.6)

public struct VerdictChip: View {
    var verdict: Verdict

    public init(verdict: Verdict) { self.verdict = verdict }

    public var label: String { verdict.label }

    public var body: some View {
        Text(verdict.label)
            .font(AppFonts.sys(SysStyle.label.size, bold: true))
            .foregroundColor(textColor)
            .padding(.horizontal, 9).padding(.vertical, 4)
            .background(background)
            .fixedSize()
            .accessibilityLabel(verdict.spokenLabel)
    }

    private var textColor: Color {
        switch verdict {
        case .works: return Theme.worksInk
        case .partly: return Theme.paper
        case .notYet: return Theme.noInk
        case .unknown, .untested: return Theme.ink2
        }
    }

    private var background: Color {
        switch verdict {
        case .works: return Theme.works
        case .partly: return Theme.ink
        case .notYet: return Theme.no
        case .unknown, .untested: return Theme.pale
        }
    }
}

// MARK: progress (DESIGN.md 5.7 and 2.6)

/// 24 high with the border, a paper trough, a 2 px inset and a flat ink fill. `fraction == nil` is the one moving thing
/// in the app: an ink block 20 percent of the bar wide that jumps 8 px every 120 ms and wraps. With Reduce Motion on
/// it is parked at the left.
public struct HardProgressBar: View {
    var fraction: Double?
    var failed = false
    var label: String
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isSnapshot) private var snapshot

    public init(fraction: Double?, failed: Bool = false, label: String) {
        self.fraction = fraction; self.failed = failed; self.label = label
    }

    public var body: some View {
        GeometryReader { geo in
            let inner = max(0, geo.size.width - 4)
            ZStack(alignment: .leading) {
                Rectangle().fill(Theme.paper)
                if let fraction {
                    Rectangle().fill(failed ? Theme.red : Theme.ink)
                        .frame(width: inner * CGFloat(min(1, max(0, fraction))), height: 20)
                        .padding(2)
                } else if reduceMotion {
                    block(inner: inner, tick: 0)
                } else if snapshot {
                    block(inner: inner, tick: 12)
                } else {
                    TimelineView(.periodic(from: .now, by: 0.12)) { context in
                        block(inner: inner, tick: Int(context.date.timeIntervalSinceReferenceDate / 0.12))
                    }
                }
            }
            .clipped()
        }
        .frame(height: 24)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.border))
        .accessibilityElement()
        .accessibilityLabel(label)
        .accessibilityValue(fraction.map { "\(Int((min(1, max(0, $0)) * 100).rounded())) percent" } ?? "working")
    }

    private func block(inner: CGFloat, tick: Int) -> some View {
        let width = inner * 0.2
        let x = inner > 0 ? CGFloat((tick * 8) % max(1, Int(inner))) : 0
        return Rectangle().fill(Theme.ink).frame(width: width, height: 20)
            .offset(x: 2 + x)
    }
}

// MARK: form controls (DESIGN.md 5.4 and 5.5)

/// A 22 square tick with a label that wraps. The whole row is the button.
public struct Tick: View {
    @Binding var isOn: Bool
    var label: String
    @FocusState private var focused: Bool

    public init(isOn: Binding<Bool>, label: String) { self._isOn = isOn; self.label = label }

    public var body: some View {
        Button { isOn.toggle() } label: {
            HStack(alignment: .top, spacing: 12) {
                TickSquare(isOn: isOn)
                Text(label).voice(.body).multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: 640, alignment: .leading)
            }
            .contentShape(Rectangle())
            .overlay { if focused { FocusRing(cornerRadius: 0, gap: 3).padding(-3) } }
        }
        .buttonStyle(.plain)
        .focused($focused)
        .focusEffectDisabled()
        .accessibilityLabel(label)
        .accessibilityValue(isOn ? "ticked" : "not ticked")
        .accessibilityAddTraits(.isToggle)
    }
}

private struct TickSquare: View {
    var isOn: Bool

    var body: some View {
        ZStack {
            Rectangle().fill(Theme.paper)
            Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.border)
            if isOn {
                Path { p in
                    p.move(to: CGPoint(x: 5, y: 11)); p.addLine(to: CGPoint(x: 9, y: 15)); p.addLine(to: CGPoint(x: 16, y: 6))
                }.stroke(Theme.ink, style: StrokeStyle(lineWidth: 3, lineCap: .butt, lineJoin: .miter))
            }
        }
        .frame(width: 22, height: 22)
    }
}

/// The same square for a `Toggle` whose label is more than a line of text.
public struct CheckboxStyle: ToggleStyle {
    public init() {}

    public func makeBody(configuration: Configuration) -> some View {
        Button { configuration.isOn.toggle() } label: {
            HStack(alignment: .top, spacing: 12) {
                TickSquare(isOn: configuration.isOn)
                configuration.label.multilineTextAlignment(.leading)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isToggle)
        .accessibilityValue(configuration.isOn ? "ticked" : "not ticked")
    }
}

/// A bordered field. Native fields cannot be drawn by ImageRenderer, so snapshots get a stand-in.
public struct FieldBox: View {
    var label: String
    var placeholder = ""
    @Binding var text: String
    var secure = false
    var maxLength: Int?
    var onBlur: (() -> Void)?
    @Environment(\.isSnapshot) private var snapshot
    @FocusState private var focused: Bool

    public init(label: String, placeholder: String = "", text: Binding<String>, secure: Bool = false, maxLength: Int? = nil,
                onBlur: (() -> Void)? = nil) {
        self.label = label; self.placeholder = placeholder; self._text = text; self.secure = secure
        self.maxLength = maxLength; self.onBlur = onBlur
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label).sys(.label, color: Theme.muted)
            Group {
                if snapshot {
                    Group {
                        if text.isEmpty {
                            Text(placeholder).sys(.body, color: Theme.muted)
                        } else {
                            Text(secure ? String(repeating: "\u{2022}", count: text.count) : text).sys(.body)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                } else if secure {
                    SecureField("", text: $text, prompt: prompt).textFieldStyle(.plain).font(AppFonts.sys(SysStyle.body.size))
                        .foregroundColor(Theme.ink).focused($focused)
                } else {
                    TextField("", text: $text, prompt: prompt).textFieldStyle(.plain).font(AppFonts.sys(SysStyle.body.size))
                        .foregroundColor(Theme.ink).autocorrectionDisabled().focused($focused)
                }
            }
            .padding(.horizontal, 10).padding(.vertical, 8)
            .frame(minHeight: 38)
            .background(Theme.paper)
            .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.border))
            .overlay { if focused { FocusRing(cornerRadius: 0, gap: 3) } }
            .focusEffectDisabled()
            .accessibilityElement(children: snapshot ? .ignore : .contain)
            .accessibilityLabel(label)
        }
        .onChange(of: text) { _, new in
            if let maxLength, new.count > maxLength { text = String(new.prefix(maxLength)) }
        }
        .onChange(of: focused) { _, now in if !now { onBlur?() } }
    }

    private var prompt: Text? {
        placeholder.isEmpty ? nil : Text(placeholder).foregroundColor(Theme.muted).font(AppFonts.sys(SysStyle.body.size))
    }
}

/// A field's problem text: one line that is always reserved so nothing jumps.
public struct Problem: View {
    var text: String?
    var good = false

    public init(text: String?, good: Bool = false) { self.text = text; self.good = good }

    public var body: some View {
        Text(text ?? " ")
            .sys(.label, color: good ? Theme.muted : Theme.red)
            .frame(minHeight: 22, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
    }
}

// MARK: scrolling

/// The panel body (DESIGN.md 3). When the content does not fit, a fade covers the bottom edge while there is more
/// below and a thumb that stays on screen shows the position. ImageRenderer cannot draw a ScrollView, so snapshots
/// lay the content out by hand, clipped at the same place.
public struct Scroller<Content: View>: View {
    var startAtEnd: Bool
    @Environment(\.isSnapshot) private var snapshot
    @ViewBuilder var content: Content

    /// `startAtEnd` opens an overflowing page scrolled to its end, so that what is there is on screen.
    public init(startAtEnd: Bool = false, @ViewBuilder content: () -> Content) {
        self.startAtEnd = startAtEnd
        self.content = content()
    }

    public var body: some View {
        GeometryReader { view in
            Group {
                if snapshot {
                    measured(view.size.height)
                        .frame(width: view.size.width, height: view.size.height, alignment: startAtEnd ? .bottomLeading : .topLeading)
                        .clipped()
                } else {
                    ScrollView { measured(view.size.height) }
                        .scrollIndicators(.hidden)
                        .defaultScrollAnchor(startAtEnd ? .bottom : .top)
                }
            }
            .coordinateSpace(name: ScrollFrame.space)
            .overlayPreferenceValue(ScrollFrame.self) { ScrollHint(content: $0, height: view.size.height) }
        }
    }

    private func measured(_ height: CGFloat) -> some View {
        content
            .fixedSize(horizontal: false, vertical: true)
            .frame(minHeight: height, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
            .background(GeometryReader { g in
                Color.clear.preference(key: ScrollFrame.self, value: g.frame(in: .named(ScrollFrame.space)))
            })
    }
}

private struct ScrollFrame: PreferenceKey {
    static let space = "scroller"
    static let defaultValue = CGRect.zero
    static func reduce(value: inout CGRect, nextValue: () -> CGRect) {
        let next = nextValue()
        if next != .zero { value = next }
    }
}

private struct ScrollHint: View {
    var content: CGRect
    var height: CGFloat

    var body: some View {
        if content.height > height + 1 {
            let thumb = max(30, height * height / content.height)
            let position = min(1, max(0, -content.minY / (content.height - height)))
            ZStack(alignment: .topTrailing) {
                if content.maxY > height + 1 {
                    LinearGradient(colors: [Theme.paper.opacity(0), Theme.paper], startPoint: .top, endPoint: .bottom)
                        .frame(height: 24)
                        .frame(maxHeight: .infinity, alignment: .bottom)
                }
                Rectangle().fill(Theme.muted)
                    .frame(width: 6, height: thumb)
                    .offset(x: -4, y: position * (height - thumb))
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }
}

/// The license box (DESIGN.md 5.14): 1 px ink border, paper, selectable, a tab stop with a name.
public struct LicenseBox: View {
    var text: String
    var height: CGFloat
    @Environment(\.isSnapshot) private var snapshot
    @FocusState private var focused: Bool

    public init(text: String, height: CGFloat) { self.text = text; self.height = height }

    public var body: some View {
        Group {
            if snapshot {
                GeometryReader { geo in
                    paragraph.frame(width: geo.size.width, height: geo.size.height, alignment: .topLeading).clipped()
                }
            } else {
                ScrollView { paragraph }.scrollIndicators(.visible)
                    .focusable().focused($focused).focusEffectDisabled()
            }
        }
        .frame(height: height)
        .background(Theme.paper)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: 1))
        .overlay { if focused { FocusRing(cornerRadius: 0, gap: 3) } }
        .accessibilityLabel(Texts.licenseBoxName)
    }

    private var paragraph: some View {
        Text(text).voice(.small, color: Theme.ink2)
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(14)
    }
}

// MARK: details and errors (DESIGN.md 5.9 and 5.10)

/// "Details": closed by default, a real button so Tab and Space work, and VoiceOver says collapsed or expanded.
public struct DetailsDisclosure: View {
    var lines: [String]
    /// Shown as "Details (3 notes)" once there is something in it.
    var count: Int?
    @State private var expanded: Bool
    @FocusState private var focused: Bool
    @Environment(\.lineColor) private var line

    public init(lines: [String], count: Int? = nil, expanded: Bool = false) {
        self.lines = lines
        self.count = count
        _expanded = State(initialValue: expanded)
    }

    private var title: String {
        guard let count, count > 0 else { return "Details" }
        return "Details (\(count) \(count == 1 ? "note" : "notes"))"
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Button { expanded.toggle() } label: {
                HStack(spacing: 6) {
                    Text(expanded ? "\u{25BE}" : "\u{25B8}").font(AppFonts.sys(SysStyle.label.size, bold: true)).frame(width: 12)
                    Text(title).font(AppFonts.sys(SysStyle.label.size, bold: true)).underline()
                }
                .foregroundColor(Theme.ink2)
                .padding(.horizontal, 4).padding(.vertical, 2)
                .frame(minHeight: 28)
                .overlay { if focused { FocusRing(cornerRadius: 0, gap: 1) } }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .focused($focused)
            .focusEffectDisabled()
            .accessibilityLabel(title)
            .accessibilityValue(expanded ? "expanded" : "collapsed")
            if expanded {
                VStack(alignment: .leading, spacing: 4) {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(lines.enumerated()), id: \.offset) { _, text in
                            Text(text).machine().textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .overlay(Rectangle().strokeBorder(line, lineWidth: 1))
                    SysLink(title: Texts.copyDetails) {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(lines.joined(separator: "\n"), forType: .string)
                    }
                }
            }
        }
    }
}

/// A plain message, what to do, one primary button, and the raw text under "Details".
public struct ErrorPanel: View {
    var failure: UserFailure
    var detailsOpen = false
    /// A line under the notice, for example the half written drive warning.
    var extra: String?
    /// At most one plain button beside the primary one.
    var secondary: (title: String, run: () -> Void)?
    var action: () -> Void
    @AccessibilityFocusState private var focusPrimary: Bool

    public init(failure: UserFailure, detailsOpen: Bool = false, extra: String? = nil,
                secondary: (title: String, run: () -> Void)? = nil, action: @escaping () -> Void) {
        self.failure = failure; self.detailsOpen = detailsOpen; self.extra = extra; self.secondary = secondary; self.action = action
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Notice(kind: .warning) {
                Text(failure.message).sys(.label, bold: true)
                Text(failure.todo).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                if let extra { Text(extra).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true).padding(.top, 4) }
            }
            HStack(spacing: 12) {
                SysButton(title: failure.action.label, kind: .primary, action: action)
                    .accessibilityFocused($focusPrimary)
                if let secondary { SysButton(title: secondary.title, action: secondary.run) }
            }
            .padding(.leading, 5).padding(.vertical, 5)
            if !failure.details.isEmpty {
                DetailsDisclosure(lines: failure.details.components(separatedBy: "\n"), expanded: detailsOpen)
            }
        }
        .task { focusPrimary = true }
    }
}

// MARK: update banner (DESIGN.md 5.8)

/// A calm note that a new version exists. Not a warning, so no red.
public struct UpdateBanner: View {
    var state: UpdateState
    var update: () -> Void
    var later: () -> Void
    var openPage: () -> Void = {}

    public init(state: UpdateState, update: @escaping () -> Void, later: @escaping () -> Void, openPage: @escaping () -> Void = {}) {
        self.state = state; self.update = update; self.later = later; self.openPage = openPage
    }

    public var body: some View {
        HStack(spacing: 12) {
            Text(message).sys(.label, bold: true)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            if state == .idle {
                SysButton(title: "Update", action: update)
            }
            if state == .unsigned {
                SysButton(title: "Open download page", action: openPage)
            }
            if state != .working {
                SysButton(title: "Later", action: later)
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 4)
        .background(Theme.paper)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.border))
        .background(Rectangle().fill(Theme.ink).offset(x: Theme.drop, y: Theme.drop))
        .padding(.trailing, Theme.drop).padding(.bottom, Theme.drop)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Update")
    }

    public var message: String {
        switch state {
        case .idle: return "A new version of Anathema is available."
        case .working: return "Updating\u{2026} Anathema will restart."
        case .unsigned: return "This update isn\u{2019}t signed by Anathema, so it wasn\u{2019}t installed."
        case .openedPage: return "We couldn\u{2019}t install the update here, so the download page is open in your browser."
        }
    }
}

// MARK: dialog (DESIGN.md 5.13)

/// The modal panel: paper, 2 px ink, shadow, a title, a body and buttons on the right. It is shown in a system sheet,
/// so focus, Escape and VoiceOver behave natively.
public struct DialogPanel<Body: View, Buttons: View>: View {
    var title: String
    var width: CGFloat = 520
    @ViewBuilder var content: Body
    @ViewBuilder var buttons: Buttons

    public init(title: String, width: CGFloat = 520, @ViewBuilder content: () -> Body, @ViewBuilder buttons: () -> Buttons) {
        self.title = title; self.width = width; self.content = content(); self.buttons = buttons()
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(title).sys(.brand, bold: true)
                .accessibilityAddTraits(.isHeader)
            content
            HStack(spacing: 12) {
                Spacer(minLength: 0)
                buttons
            }
            .padding(.top, 4).padding(.trailing, 5).padding(.bottom, 5)
        }
        .padding(24)
        .frame(width: width, alignment: .leading)
        .background(Theme.paper)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.border))
        .background(Rectangle().fill(Theme.ink).offset(x: Theme.drop, y: Theme.drop))
        .padding(.trailing, Theme.drop).padding(.bottom, Theme.drop)
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isModal)
    }
}

// MARK: numbered steps (DESIGN.md 5.12)

public struct NumberedSteps: View {
    var steps: [String]

    public init(steps: [String]) { self.steps = steps }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(Array(steps.enumerated()), id: \.offset) { i, step in
                HStack(alignment: .top, spacing: 0) {
                    Text(String(format: "%02d", i + 1)).sys(.body, bold: true, color: Theme.muted)
                        .frame(width: 32, alignment: .leading)
                        .accessibilityHidden(true)
                    Text(step).voice(.body).frame(maxWidth: 640, alignment: .leading).fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Step \(i + 1). \(step)")
            }
        }
    }
}

// MARK: part rows

public struct PartRow: View {
    var row: CheckRow
    var detailsOpen = false

    public init(row: CheckRow, detailsOpen: Bool = false) { self.row = row; self.detailsOpen = detailsOpen }

    public var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .top, spacing: 0) {
                Text(Texts.partTitle(row.item)).sys(.label, bold: true, color: Theme.muted)
                    .frame(width: 104, alignment: .leading).padding(.top, 6)
                VStack(alignment: .leading, spacing: 2) {
                    Text(row.count > 1 ? "\(row.displayName)  \u{00D7}\(row.count)" : row.displayName).voice(.title).fixedSize(horizontal: false, vertical: true)
                    if !row.detail.isEmpty {
                        Text(row.detail).voice(.small, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                VerdictChip(verdict: row.verdict).frame(width: 102, alignment: .trailing).padding(.top, 4)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(row.spokenSummary)
            if !row.technical.isEmpty {
                DetailsDisclosure(lines: row.technical, expanded: detailsOpen).padding(.leading, 104)
            }
        }
        .padding(.vertical, 8)
        .overlay(alignment: .top) { Rule() }
        .accessibilityElement(children: .contain)
    }
}
