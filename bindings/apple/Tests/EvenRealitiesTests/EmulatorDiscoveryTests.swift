import XCTest
@testable import EvenRealities

@MainActor
final class EmulatorDiscoveryTests: XCTestCase {
    private func address(_ text: String, family: Int32, zone: UInt32 = 0) -> Data {
        if family == AF_INET {
            var value = sockaddr_in()
            value.sin_len = UInt8(MemoryLayout<sockaddr_in>.size); value.sin_family = sa_family_t(AF_INET)
            XCTAssertEqual(inet_pton(AF_INET, text, &value.sin_addr), 1)
            return withUnsafeBytes(of: value) { Data($0) }
        }
        var value = sockaddr_in6()
        value.sin6_len = UInt8(MemoryLayout<sockaddr_in6>.size); value.sin6_family = sa_family_t(AF_INET6); value.sin6_scope_id = zone
        XCTAssertEqual(inet_pton(AF_INET6, text, &value.sin6_addr), 1)
        return withUnsafeBytes(of: value) { Data($0) }
    }

    func testIPv4ComesBeforeIPv6AndALinkLocalAddressKeepsItsZone() {
        let v4 = address("192.0.2.7", family: AF_INET), v6 = address("2001:db8::7", family: AF_INET6)
        XCTAssertEqual(preferredHost([v6, v4]), "192.0.2.7")
        XCTAssertEqual(preferredHost([v6]), "2001:db8::7")
        let loopback = if_nametoindex("lo0")
        XCTAssertEqual(preferredHost([address("fe80::7", family: AF_INET6, zone: loopback)]), "fe80::7%lo0")
        XCTAssertNil(preferredHost([]))
        XCTAssertNil(preferredHost([Data([1, 2])]))
    }

    /// Publishes a service on this computer's own network and browses for it.
    func testAnAdvertisedBridgeFollowsItsTXTRecordUntilItStops() async throws {
        let name = "even-test-\(UUID().uuidString.prefix(8))"
        func record(_ version: String, _ path: String) -> Data {
            NetService.data(fromTXTRecord: ["v": version, "backend": "renode", "fw": "1", "path": path].mapValues { Data($0.utf8) })
        }
        let service = NetService(domain: "local.", type: "_even-emu._tcp.", name: name, port: 47_999)
        service.setTXTRecord(record("1", "/first"))
        service.publish()
        defer { service.stop() }
        let discovery = EmulatorDiscovery()
        defer { discovery.stop() }
        discovery.start()
        func bridge() -> URL? { discovery.bridges.first { $0.name == name }?.url }
        func until(_ what: String, _ condition: () -> Bool) async throws {
            let end = Date().addingTimeInterval(20)
            while !condition() {
                guard Date() < end else { return XCTFail("Timed out: \(what). Error: \(discovery.error ?? "none")") }
                try await Task.sleep(nanoseconds: 50_000_000)
            }
        }
        try await until("the service is found") { bridge()?.path == "/first" }
        let host = try XCTUnwrap(bridge()?.host)
        var parsed = in_addr()
        XCTAssertEqual(inet_pton(AF_INET, host, &parsed), 1, "\(host) is not an IPv4 address")
        service.setTXTRecord(record("1", "/second"))
        try await until("the new path") { bridge()?.path == "/second" }
        service.setTXTRecord(record("2", "/second"))
        try await until("an unknown version is left out") { bridge() == nil }
        service.setTXTRecord(record("1", "/third"))
        try await until("the bridge is back") { bridge()?.path == "/third" }
        service.stop()
        try await until("the bridge is gone") { bridge() == nil }
    }
}
