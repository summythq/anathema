import Foundation
import XCTest
@testable import AnathemaKit

/// A web server for one test on 127.0.0.1 that keeps what it was sent. A stubbed URLProtocol would not do: URLSession
/// adds its own headers after that point.
final class HeaderServer: @unchecked Sendable {
    let port: UInt16
    private let fd: Int32
    private let lock = NSLock()
    private var heads: [String] = []
    var requests: [String] { lock.lock(); defer { lock.unlock() }; return heads }

    init() throws {
        let s = socket(AF_INET, SOCK_STREAM, 0)
        fd = s
        var a = sockaddr_in()
        a.sin_len = UInt8(MemoryLayout<sockaddr_in>.size); a.sin_family = sa_family_t(AF_INET)
        a.sin_addr.s_addr = inet_addr("127.0.0.1")
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        let bound = withUnsafeMutablePointer(to: &a) { p in
            p.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(s, $0, len) == 0 && listen(s, 8) == 0 && getsockname(s, $0, &len) == 0 }
        }
        guard bound else { throw URLError(.cannotConnectToHost) }
        port = UInt16(bigEndian: a.sin_port)
        Thread.detachNewThread { [weak self] in
            while true {
                let c = accept(s, nil, nil)
                guard c >= 0 else { return }
                var data = Data(), buf = [UInt8](repeating: 0, count: 4096)
                while data.range(of: Data("\r\n\r\n".utf8)) == nil {
                    let n = read(c, &buf, buf.count)
                    if n <= 0 { break }
                    data.append(contentsOf: buf[0..<n])
                }
                self?.add(String(decoding: data, as: UTF8.self))
                let reply = "HTTP/1.1 200 OK\r\nSet-Cookie: seen=1; Path=/; Max-Age=9999\r\nETag: \"abc\"\r\nCache-Control: max-age=9999\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]"
                _ = reply.withCString { write(c, $0, strlen($0)) }
                close(c)
            }
        }
    }

    private func add(_ s: String) { lock.lock(); heads.append(s); lock.unlock() }
    func stop() { shutdown(fd, SHUT_RDWR); close(fd) }
}

final class RequestTests: XCTestCase {
    /// Header names and values as sent, lower case names.
    private func headers(_ request: String) -> [String: String] {
        var out: [String: String] = [:]
        for line in request.components(separatedBy: "\r\n").dropFirst() {
            guard let i = line.firstIndex(of: ":") else { continue }
            out[line[..<i].lowercased()] = line[line.index(after: i)...].trimmingCharacters(in: .whitespaces)
        }
        return out
    }

    func testARequestSaysNothingAboutTheAppTheUserOrTheMac() async throws {
        let server = try HeaderServer()
        defer { server.stop() }
        let feed = URL(string: "http://127.0.0.1:\(server.port)/releases.json")!
        let checker = UpdateChecker(appVersion: "7.8.9", bundle: BundleInfo(installer: "7.8.9"), cacheFile: nil, flavor: .app, feedURL: feed,
                                    serials: SerialStore(load: { 0 }, save: { _ in }))
        // twice: the second one would carry the cookie and the ETag of the first
        _ = await checker.outcome(useCache: false)
        _ = await checker.outcome(useCache: false)
        let (status, body) = try await DownloadTransport.network.open(feed)
        for try await _ in body {}
        XCTAssertEqual(status, 200)
        XCTAssertEqual(server.requests.count, 3)
        for r in server.requests {
            let h = headers(r)
            XCTAssertEqual(Set(h.keys).subtracting(["host", "connection", "accept", "accept-encoding", "accept-language", "user-agent", "cache-control", "pragma",
                                                    "priority"]), [], r)
            XCTAssertEqual(h["user-agent"], "Anathema", r)
            XCTAssertEqual(h["accept-language"], "en", r)
            XCTAssertFalse(r.contains("7.8.9"), r)
        }
    }

    func testTheInstallerStillSaysWhichOneItIs() {
        func agent(_ f: UpdateFlavor) -> String? {
            UpdateChecker(appVersion: "7.8.9", bundle: BundleInfo(installer: "7.8.9"), cacheFile: nil, flavor: f)
                .request(UpdateLogic.releasesURL, accept: "x").value(forHTTPHeaderField: "User-Agent")
        }
        XCTAssertEqual(agent(.installer), "Anathema-Installer/7.8.9")
        for f in [UpdateFlavor.app, .system, .drivers] { XCTAssertEqual(agent(f), "Anathema") }
    }
}
