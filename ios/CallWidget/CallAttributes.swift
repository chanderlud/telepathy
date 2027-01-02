import ActivityKit
import Foundation

struct CallAttributes: ActivityAttributes {
  struct ContentState: Codable, Hashable {
    let name: String
    let muted: Bool
    let deafened: Bool
    let reconnecting: Bool
    let waiting: Bool
  }

  let generation: Int64
  let room: Bool
  let startedAt: Date

  var url: URL? { URL(string: "telepathy://call/\(generation)") }
}
