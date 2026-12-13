import SwiftUI
import AnathemaUI

/// A vertical scroll view with its indicator on. In snapshots the content is shown at its full height instead,
/// and the canvas grows to fit it.
struct Scrolling<Content: View>: View {
    @Environment(\.isSnapshot) private var snapshot
    @ViewBuilder var content: Content

    var body: some View {
        if snapshot {
            content.fixedSize(horizontal: false, vertical: true)
        } else {
            ScrollView(.vertical) { content }
                .scrollIndicators(.visible)
        }
    }
}
