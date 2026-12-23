import SwiftUI
import AnathemaUI

struct LinksView: View {
    @Environment(\.openURL) private var openURL

    var body: some View {
        Scrolling {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Links.all, id: \.title) { link in
                Button { openURL(link.url) } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 14) {
                        Text(link.title).sysText(16, bold: true).frame(width: 130 * AppFonts.textScale, alignment: .leading)
                        Text(link.detail).voice(19, color: Theme.ink2)
                        Spacer(minLength: 0)
                    }
                    .padding(.vertical, 12)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .overlay(alignment: .bottom) { Rectangle().fill(Theme.rule).frame(height: 1) }
                .accessibilityLabel("\(link.title). \(link.detail) Opens in your browser.")
                .accessibilityAddTraits(.isLink)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.bottom, 12)
        }
    }
}
