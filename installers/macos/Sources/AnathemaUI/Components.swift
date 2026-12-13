import AppKit
import SwiftUI
import AnathemaKit

// MARK: text styles

extension View {
    public func sysText(_ size: CGFloat = 15, bold: Bool = false, color: Color = Theme.ink) -> some View {
        font(AppFonts.sys(size, bold: bold)).foregroundColor(color)
    }

    public func voice(_ size: CGFloat = 21, color: Color = Theme.ink) -> some View {
        font(AppFonts.serif(size)).foregroundColor(color)
    }

    public func machine(_ size: CGFloat = 11, color: Color = Theme.ink2) -> some View {
        font(AppFonts.mono(size)).foregroundColor(color)
    }
}

// MARK: diagonal stripes

public struct Hatch: View {
    public enum Lean { case slash, backslash }
    var lean: Lean
    var period: CGFloat
    /// Width of the `stripe` colour inside each period (perpendicular to the lines).
    var band: CGFloat
    var stripe: Color
    var gap: Color?

    public init(lean: Lean, period: CGFloat, band: CGFloat, stripe: Color, gap: Color? = nil) {
        self.lean = lean; self.period = period; self.band = band; self.stripe = stripe; self.gap = gap
    }

    public var body: some View {
        Canvas { ctx, size in
            if let gap { ctx.fill(Path(CGRect(origin: .zero, size: size)), with: .color(gap)) }
            let k = CGFloat(2).squareRoot()
            let step = period * k, width = band * k
            let h = size.height
            var c = -h
            while c < size.width + h {
                var p = Path()
                switch lean {
                case .slash:
                    p.move(to: CGPoint(x: c, y: 0)); p.addLine(to: CGPoint(x: c + width, y: 0))
                    p.addLine(to: CGPoint(x: c + width - h, y: h)); p.addLine(to: CGPoint(x: c - h, y: h))
                case .backslash:
                    p.move(to: CGPoint(x: c, y: 0)); p.addLine(to: CGPoint(x: c + width, y: 0))
                    p.addLine(to: CGPoint(x: c + width + h, y: h)); p.addLine(to: CGPoint(x: c + h, y: h))
                }
                p.closeSubpath()
                ctx.fill(p, with: .color(stripe))
                c += step
            }
        }
        .clipped()
        .accessibilityHidden(true)
    }
}

// MARK: window

public struct WindowPanel<Content: View>: View {
    var title: String
    @ViewBuilder var content: Content

    public init(title: String, @ViewBuilder content: () -> Content) { self.title = title; self.content = content() }

    public var body: some View {
        VStack(spacing: 0) {
            TitleBar(title: title)
            content
        }
        .background(Theme.white)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.line))
        .background(Rectangle().fill(Theme.ink).offset(x: Theme.drop, y: Theme.drop))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }
}

public struct TitleBar: View {
    var title: String

    public init(title: String) { self.title = title }

    public var body: some View {
        ZStack {
            // Three thin ink lines, as in the kit's title bar.
            Canvas { ctx, size in
                for y in [9, 14, 19] as [CGFloat] {
                    ctx.fill(Path(CGRect(x: 0, y: y, width: size.width, height: 1)), with: .color(Theme.ink))
                }
            }
            Text(title).sysText(16, bold: true)
                .padding(.horizontal, 12)
                .background(Theme.white)
                .accessibilityAddTraits(.isHeader)
        }
        .frame(height: 28)
        .background(Theme.white)
        .overlay(alignment: .bottom) { Rectangle().fill(Theme.ink).frame(height: Theme.line) }
        .frame(height: 30, alignment: .top)
        .accessibilityElement(children: .combine)
    }
}

// MARK: buttons

public struct SysButtonStyle: ButtonStyle {
    var isDefault = false
    public init(isDefault: Bool = false) { self.isDefault = isDefault }
    @Environment(\.isEnabled) private var enabled
    @Environment(\.isFocused) private var focused

    public func makeBody(configuration: Configuration) -> some View {
        let pressed = configuration.isPressed && enabled
        configuration.label
            .font(AppFonts.sys(17, bold: true))
            .foregroundColor(pressed ? Theme.white : (enabled ? Theme.ink : Theme.ink3))
            .padding(.horizontal, 20).padding(.vertical, 10)
            .frame(minHeight: 44)
            .background(RoundedRectangle(cornerRadius: 10).fill(pressed ? Theme.ink : Theme.white))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(enabled ? Theme.ink : Theme.rule, lineWidth: Theme.line))
            .background {
                if isDefault {
                    // The thick ring: 2px white gap, then 3px ink.
                    RoundedRectangle(cornerRadius: 15).strokeBorder(enabled ? Theme.ink : Theme.rule, lineWidth: 3).padding(-5)
                }
            }
            .overlay {
                if focused { RoundedRectangle(cornerRadius: 13).strokeBorder(Theme.blade, lineWidth: 2).padding(-7) }
            }
            .padding(6)
    }
}

/// `isDefault` also makes Return trigger it.
public struct SysButton: View {
    var title: String
    var isDefault = false
    /// Escape triggers it. Only for Back, and never where leaving is not safe.
    var isCancel = false
    var action: () -> Void

    public init(title: String, isDefault: Bool = false, isCancel: Bool = false, action: @escaping () -> Void) {
        self.title = title; self.isDefault = isDefault; self.isCancel = isCancel; self.action = action
    }

    public var body: some View {
        if isDefault {
            Button(action: action) { Text(title) }
                .buttonStyle(SysButtonStyle(isDefault: true))
                .keyboardShortcut(.defaultAction)
                .accessibilityLabel(title)
        } else if isCancel {
            Button(action: action) { Text(title) }
                .buttonStyle(SysButtonStyle())
                .keyboardShortcut(.cancelAction)
                .accessibilityLabel(title)
        } else {
            Button(action: action) { Text(title) }
                .buttonStyle(SysButtonStyle())
                .accessibilityLabel(title)
        }
    }
}

// MARK: chips

public struct VerdictChip: View {
    var verdict: Verdict

    public init(verdict: Verdict) { self.verdict = verdict }

    public var label: String { verdict.label }

    public var body: some View {
        Text(label)
            .font(AppFonts.sys(14, bold: true))
            .foregroundColor(textColor)
            .padding(.horizontal, 12).padding(.vertical, 6)
            .background(background)
            .overlay(Rectangle().strokeBorder(border, lineWidth: Theme.line))
            .fixedSize()
            .accessibilityLabel(verdict.spokenLabel)
    }

    private var textColor: Color {
        switch verdict {
        case .works: return Theme.signalInk
        case .partly: return Theme.ink
        case .notYet: return Theme.noInk
        case .unknown, .untested: return Theme.ink2
        }
    }

    private var border: Color { verdict == .notYet ? Theme.no : Theme.ink }

    @ViewBuilder private var background: some View {
        switch verdict {
        case .works: Theme.signal
        case .partly: Hatch(lean: .backslash, period: 6, band: 3, stripe: Theme.hatch, gap: Theme.white)
        case .notYet: Theme.no
        case .unknown, .untested: Theme.rule
        }
    }
}

// MARK: warning box

public struct HazardBox<Content: View>: View {
    @ViewBuilder var content: Content

    public init(@ViewBuilder content: () -> Content) { self.content = content() }

    public var body: some View {
        HStack(spacing: 0) {
            Hatch(lean: .slash, period: 12, band: 6, stripe: Theme.blade, gap: Theme.white)
                .frame(width: 24)
                .overlay(alignment: .trailing) { Rectangle().fill(Theme.ink).frame(width: Theme.line) }
                .padding(.trailing, 2)
            VStack(alignment: .leading, spacing: 6) { content }
                .padding(.vertical, 14).padding(.leading, 14).padding(.trailing, 18)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .fixedSize(horizontal: false, vertical: true)
        .background(Theme.white)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.line))
        .accessibilityElement(children: .combine)
    }
}

// MARK: progress

public struct HardProgressBar: View {
    var fraction: Double
    var failed = false
    var label: String

    public init(fraction: Double, failed: Bool = false, label: String) {
        self.fraction = fraction; self.failed = failed; self.label = label
    }

    public var body: some View {
        GeometryReader { geo in
            ZStack(alignment: .leading) {
                Rectangle().fill(Theme.white)
                Rectangle().fill(failed ? Theme.blade : Theme.ink)
                    .frame(width: max(0, (geo.size.width - 4) * CGFloat(min(1, max(0, fraction)))))
                    .padding(2)
            }
        }
        .frame(height: 24)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.line))
        .accessibilityElement()
        .accessibilityLabel(label)
        .accessibilityValue("\(Int((min(1, max(0, fraction)) * 100).rounded())) percent")
    }
}

// MARK: form controls

public struct CheckboxStyle: ToggleStyle {
    public init() {}
    public func makeBody(configuration: Configuration) -> some View {
        Button { configuration.isOn.toggle() } label: {
            HStack(alignment: .top, spacing: 12) {
                ZStack {
                    Rectangle().fill(Theme.white)
                    Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.line)
                    if configuration.isOn {
                        Path { p in
                            p.move(to: CGPoint(x: 5, y: 11)); p.addLine(to: CGPoint(x: 9, y: 15)); p.addLine(to: CGPoint(x: 16, y: 6))
                        }.stroke(Theme.ink, style: StrokeStyle(lineWidth: 3, lineCap: .butt, lineJoin: .miter))
                    }
                }
                .frame(width: 22, height: 22)
                configuration.label.multilineTextAlignment(.leading)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isButton)
        .accessibilityValue(configuration.isOn ? "ticked" : "not ticked")
    }
}

/// A bordered field. Native fields cannot be drawn by ImageRenderer, so snapshots get a stand-in.
public struct FieldBox: View {
    var label: String
    @Binding var text: String
    var secure = false
    @Environment(\.isSnapshot) private var snapshot

    public init(label: String, text: Binding<String>, secure: Bool = false) {
        self.label = label; self._text = text; self.secure = secure
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label).sysText(13, color: Theme.ink3)
            Group {
                if snapshot {
                    Text(secure ? String(repeating: "\u{2022}", count: text.count) : text)
                        .font(AppFonts.sys(17)).foregroundColor(Theme.ink)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } else if secure {
                    SecureField("", text: $text).textFieldStyle(.plain).font(AppFonts.sys(17)).foregroundColor(Theme.ink)
                } else {
                    TextField("", text: $text).textFieldStyle(.plain).font(AppFonts.sys(17)).foregroundColor(Theme.ink)
                        .disableAutocorrection(true)
                }
            }
            .padding(.horizontal, 10).padding(.vertical, 8)
            .frame(minHeight: 38)
            .background(Theme.white)
            .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.line))
            .accessibilityLabel(label)
        }
    }
}

// MARK: marks

/// The pixel mark from the brand kit (13 px grid): a ring cut by a red blade.
public struct PixelMark: View {
    var size: CGFloat = 26

    public init(size: CGFloat = 26) { self.size = size }

    public var body: some View {
        ZStack {
            SVGPath(d: "M4 1h5v1h2v2h1v5h-1v2h-2v1H4v-1H2V9H1V4h1V2h2zm0 2v1H3v5h1v1h5V9h1V4H9V3z")
                .fill(Theme.ink, style: FillStyle(eoFill: true))
            SVGPath(d: "M11 0h2v2h-1v1h-1v1h-1v1H9v1H8v1H7v1H6v1H5v1H4v1H3v1H2v1H0v-2h1v-1h1V9h1V8h1V7h1V6h1V5h1V4h1V3h1V2h1V1h1z")
                .fill(Theme.blade)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// Just enough of SVG path syntax for the mark: M m H h V v L l Z z, on a 13 unit grid.
public struct SVGPath: Shape {
    var d: String

    public init(d: String) { self.d = d }

    public func path(in rect: CGRect) -> Path {
        let s = rect.width / 13
        var p = Path()
        var cur = CGPoint.zero, start = CGPoint.zero
        var cmd: Character = "M"
        var nums: [CGFloat] = []

        func flush() {
            switch cmd {
            case "M", "m", "L", "l":
                var i = 0
                while i + 1 < nums.count {
                    let rel = cmd == "m" || cmd == "l"
                    let pt = CGPoint(x: (rel ? cur.x : 0) + nums[i], y: (rel ? cur.y : 0) + nums[i + 1])
                    if (cmd == "M" || cmd == "m") && i == 0 { p.move(to: CGPoint(x: pt.x * s, y: pt.y * s)); start = pt } else { p.addLine(to: CGPoint(x: pt.x * s, y: pt.y * s)) }
                    cur = pt; i += 2
                }
            case "H", "h":
                for n in nums { cur.x = cmd == "h" ? cur.x + n : n; p.addLine(to: CGPoint(x: cur.x * s, y: cur.y * s)) }
            case "V", "v":
                for n in nums { cur.y = cmd == "v" ? cur.y + n : n; p.addLine(to: CGPoint(x: cur.x * s, y: cur.y * s)) }
            case "Z", "z":
                p.closeSubpath(); cur = start
            default: break
            }
            nums = []
        }

        var token = ""
        func endToken() { if !token.isEmpty, let v = Double(token) { nums.append(CGFloat(v)) }; token = "" }
        for ch in d {
            if ch.isLetter {
                endToken(); flush(); cmd = ch
                if ch == "Z" || ch == "z" { flush() }
            } else if ch == " " || ch == "," {
                endToken()
            } else if ch == "-" {
                endToken(); token = "-"
            } else {
                token.append(ch)
            }
        }
        endToken(); flush()
        return p
    }
}

/// A ScrollView, except in snapshots where ImageRenderer cannot draw one: the content is shown unscrolled.
public struct Scroller<Content: View>: View {
    @Environment(\.isSnapshot) private var snapshot
    @ViewBuilder var content: Content

    public init(@ViewBuilder content: () -> Content) { self.content = content() }

    public var body: some View {
        if snapshot {
            GeometryReader { geo in
                content.frame(width: geo.size.width, height: geo.size.height, alignment: .top).clipped()
            }
        } else {
            ScrollView { content }
        }
    }
}

/// "Details": closed by default, a real button so Tab and Space work, and VoiceOver says collapsed or expanded.
public struct DetailsDisclosure: View {
    var lines: [String]
    @State private var expanded: Bool

    public init(lines: [String], expanded: Bool = false) {
        self.lines = lines
        _expanded = State(initialValue: expanded)
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button { expanded.toggle() } label: {
                HStack(spacing: 6) {
                    Text(expanded ? "\u{25BE}" : "\u{25B8}").font(AppFonts.sys(14, bold: true)).frame(width: 12)
                    Text("Details").font(AppFonts.sys(13, bold: true)).underline()
                }
                .foregroundColor(Theme.ink2)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Details")
            .accessibilityValue(expanded ? "expanded" : "collapsed")
            .accessibilityAddTraits(.isButton)
            if expanded {
                VStack(alignment: .leading, spacing: 3) {
                    ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                        Text(line).machine(11).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .overlay(Rectangle().strokeBorder(Theme.rule, lineWidth: 1))
            }
        }
    }
}

/// A plain message, what to do, one button, and the raw text under "Details".
public struct ErrorPanel: View {
    var failure: UserFailure
    var detailsOpen = false
    /// An extra way out, for example "Choose another stick" next to "Try again".
    var secondary: (title: String, run: () -> Void)?
    var action: () -> Void

    public init(failure: UserFailure, detailsOpen: Bool = false, secondary: (title: String, run: () -> Void)? = nil,
                action: @escaping () -> Void) {
        self.failure = failure; self.detailsOpen = detailsOpen; self.secondary = secondary; self.action = action
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HazardBox {
                Text(failure.message).sysText(14, bold: true)
                Text(failure.todo).voice(18)
            }
            HStack {
                SysButton(title: failure.action.label, isDefault: true, action: action)
                if let secondary { SysButton(title: secondary.title, action: secondary.run) }
            }
            if !failure.details.isEmpty {
                DetailsDisclosure(lines: failure.details.components(separatedBy: "\n"), expanded: detailsOpen)
            }
        }
    }
}

// MARK: update banner

/// A small, calm note that a new version exists. Not a warning, so no hazard stripe.
public struct UpdateBanner: View {
    var state: UpdateState
    var update: () -> Void
    var later: () -> Void

    public init(state: UpdateState, update: @escaping () -> Void, later: @escaping () -> Void) {
        self.state = state; self.update = update; self.later = later
    }

    public var body: some View {
        HStack(spacing: 12) {
            Text(message).sysText(14, bold: true)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            if state == .idle {
                SysButton(title: "Update", action: update)
            }
            if state != .working {
                SysButton(title: "Later", action: later)
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 2)
        .background(Theme.white)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.line))
        .background(Rectangle().fill(Theme.ink).offset(x: Theme.drop, y: Theme.drop))
        .padding(.trailing, Theme.drop).padding(.bottom, Theme.drop)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Update")
    }

    public var message: String {
        switch state {
        case .idle: return "A new version of Anathema is available."
        case .working: return "Updating\u{2026} Anathema will restart."
        case .openedPage: return "This update could not be installed here. The download page is open in your browser."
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
            HStack(alignment: .top, spacing: 12) {
                Text(Texts.partTitle(row.item)).sysText(13, color: Theme.ink3).frame(width: 92, alignment: .leading).padding(.top, 3)
                VStack(alignment: .leading, spacing: 1) {
                    Text(row.displayName).voice(20).fixedSize(horizontal: false, vertical: true)
                    if !row.detail.isEmpty { Text(row.detail).voice(17, color: Theme.ink2).fixedSize(horizontal: false, vertical: true) }
                }
                Spacer(minLength: 8)
                VerdictChip(verdict: row.verdict)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(row.spokenSummary)
            if !row.technical.isEmpty {
                DetailsDisclosure(lines: row.technical, expanded: detailsOpen).padding(.leading, 104)
            }
        }
        .padding(.vertical, 7)
        .overlay(alignment: .bottom) { Rectangle().fill(Theme.rule).frame(height: 1) }
        .accessibilityElement(children: .contain)
    }
}
