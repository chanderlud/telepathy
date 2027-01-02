import ActivityKit
import SwiftUI
import WidgetKit

@main
struct CallWidget: Widget {
  var body: some WidgetConfiguration {
    ActivityConfiguration(for: CallAttributes.self) { context in
      let call = CallDisplay(context: context)
      VStack(spacing: 14) {
        HStack(spacing: 12) {
          call.icon
            .font(.title3)
            .frame(width: 44, height: 44)
            .background(call.tint.opacity(0.16), in: Circle())
          call.details
          call.timer.font(.title3.weight(.medium)).frame(width: 86)
        }
        call.controls
      }
      .padding(16)
      .activityBackgroundTint(Color(red: 0.075, green: 0.078, blue: 0.094))
      .activitySystemActionForegroundColor(.white)
      .widgetURL(context.attributes.url)
    } dynamicIsland: { context in
      let call = CallDisplay(context: context)
      return DynamicIsland {
        DynamicIslandExpandedRegion(.leading) {
          call.icon.font(.title2).padding(.leading, 8)
        }
        DynamicIslandExpandedRegion(.trailing) {
          call.timer.font(.headline).frame(width: 76).padding(.trailing, 8)
        }
        DynamicIslandExpandedRegion(.bottom) {
          VStack(spacing: 12) {
            call.details
            call.controls
          }
          .padding(.horizontal, 8)
          .padding(.bottom, 4)
        }
      } compactLeading: {
        call.icon
      } compactTrailing: {
        call.timer.font(.caption).frame(width: 48)
      } minimal: {
        call.icon
      }
      .widgetURL(context.attributes.url)
      .keylineTint(call.tint)
    }
  }
}

private struct CallDisplay {
  let context: ActivityViewContext<CallAttributes>
  private var state: CallAttributes.ContentState { context.state }

  var tint: Color {
    if state.reconnecting || state.muted { return .orange }
    return Color(red: 0.72, green: 0.66, blue: 1)
  }

  var icon: some View {
    let symbol = context.attributes.room ? "person.2.fill" : "phone.fill"
    let audio = state.muted ? "mic.slash.fill" : symbol
    return Image(systemName: state.reconnecting ? "arrow.triangle.2.circlepath" : audio)
      .foregroundStyle(tint)
      .accessibilityLabel(state.muted ? "Muted" : description)
  }

  var details: some View {
    VStack(alignment: .leading, spacing: 2) {
      name
      status
    }
    .frame(maxWidth: .infinity, alignment: .leading)
  }

  var controls: some View {
    HStack(spacing: 12) {
      if state.deafened {
        Label("Deafened", systemImage: "speaker.slash.fill")
          .frame(maxWidth: .infinity, minHeight: 44)
          .foregroundStyle(.secondary)
      } else if state.muted {
        button(.unmute, "Unmute", "mic.fill", Color(red: 0.333, green: 0.22, blue: 0.898))
      } else {
        button(.mute, "Mute", "mic.slash.fill", Color(red: 0.137, green: 0.145, blue: 0.169))
      }
      button(.hangUp, context.attributes.room ? "Leave Room" : "End call", "phone.down.fill",
        Color(red: 0.878, green: 0.208, blue: 0.227))
    }
    .buttonStyle(.plain)
    .foregroundStyle(.white)
    .font(.subheadline.weight(.semibold))
    .lineLimit(1)
    .minimumScaleFactor(0.8)
  }

  private func button(_ action: CallAction, _ title: String, _ icon: String, _ fill: Color)
    -> some View
  {
    Button(intent: CallControlIntent(action, activityID: context.activityID)) {
      Label(title, systemImage: icon)
        .frame(maxWidth: .infinity, minHeight: 44)
        .background(fill, in: RoundedRectangle(cornerRadius: 14))
    }
  }

  private var name: some View {
    Text(verbatim: state.name)
      .font(.headline)
      .foregroundStyle(.white)
      .lineLimit(1)
      .privacySensitive()
  }

  private var description: String {
    if state.reconnecting { return "Reconnecting" }
    if state.waiting { return "Waiting for peers" }
    return context.attributes.room ? "Room" : "Call"
  }

  private var status: some View {
    Text(state.muted ? "\(description) · Muted" : description)
      .font(.subheadline)
      .foregroundStyle(state.muted || state.reconnecting ? tint : .white.opacity(0.75))
      .lineLimit(1)
  }

  var timer: some View {
    Text(context.attributes.startedAt, style: .timer)
      .monospacedDigit()
      .foregroundStyle(tint)
      .lineLimit(1)
      .minimumScaleFactor(0.75)
      .multilineTextAlignment(.trailing)
  }
}
