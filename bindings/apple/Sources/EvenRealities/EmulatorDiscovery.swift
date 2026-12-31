import Foundation
import Combine
import EvenRealitiesCore

/// Discovers bridges on the local network. Credentials are entered separately.
@MainActor
public final class EmulatorDiscovery: NSObject, ObservableObject {
    public struct Bridge: Identifiable, Equatable {
        public let id: String
        public let name: String
        public let url: URL
    }

    @Published public private(set) var bridges: [Bridge] = []
    @Published public private(set) var error: String?
    private var browser: NetServiceBrowser?
    private var services: [String: NetService] = [:]
    private var run: EmulatorDiscoveryRun?

    public func start() {
        stop()
        bridges.removeAll()
        error = nil
        let run = EmulatorDiscoveryRun()
        guard let serviceType = run.start(available: true) else { return }
        self.run = run
        let browser = NetServiceBrowser()
        browser.delegate = self
        self.browser = browser
        browser.searchForServices(ofType: serviceType + ".", inDomain: "local.")
    }

    public func stop() {
        _ = run?.stop()
        run = nil
        browser?.stop()
        browser = nil
        services.values.forEach { $0.stop() }
        services.removeAll()
    }
}

extension EmulatorDiscovery: @preconcurrency NetServiceBrowserDelegate, @preconcurrency NetServiceDelegate {
    public func netServiceBrowser(_ browser: NetServiceBrowser, didFind service: NetService, moreComing: Bool) {
        guard self.browser === browser, run != nil else { return }
        services[service.name] = service
        service.delegate = self
        service.resolve(withTimeout: 10)
    }

    public func netServiceBrowser(_ browser: NetServiceBrowser, didRemove service: NetService, moreComing: Bool) {
        guard self.browser === browser, let run else { return }
        services.removeValue(forKey: service.name)?.stop()
        run.report(event: .lost(id: service.name)); update(run)
    }

    public func netServiceBrowser(_ browser: NetServiceBrowser, didNotSearch errorDict: [String: NSNumber]) {
        guard self.browser === browser, let run else { return }
        run.report(event: .error(message: "Could not find local emulators. Check local network access.")); update(run)
    }

    /// Called again when more addresses arrive, so an IPv4 address that comes later replaces an IPv6 one.
    public func netServiceDidResolveAddress(_ sender: NetService) {
        guard services[sender.name] === sender, run != nil else { return }
        // A bridge that restarts with another path or version changes only its TXT record.
        sender.startMonitoring()
        report(sender, txt: sender.txtRecordData())
    }

    public func netService(_ sender: NetService, didUpdateTXTRecord data: Data) {
        guard services[sender.name] === sender, run != nil else { return }
        report(sender, txt: data)
    }

    private func report(_ service: NetService, txt data: Data?) {
        guard let run, let host = preferredHost(service.addresses ?? []) ?? service.hostName else { return }
        let values = (data.map(NetService.dictionary(fromTXTRecord:)) ?? [:]).compactMapValues { String(data: $0, encoding: .utf8) }
        run.report(event: .found(service: ResolvedEmulatorService(id: service.name, host: host, port: Int32(clamping: service.port), txt: values)))
        update(run)
    }

    public func netService(_ sender: NetService, didNotResolve errorDict: [String: NSNumber]) {
        guard services[sender.name] === sender, let run else { return }
        run.report(event: .error(message: "Could not resolve \(sender.name). Try searching again.")); update(run)
    }

    private func update(_ run: EmulatorDiscoveryRun) {
        let snapshot = run.snapshot()
        bridges = snapshot.emulators.compactMap { item in URL(string: item.url).map { Bridge(id: item.id, name: item.id, url: $0) } }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        error = snapshot.error
    }
}

/// The first IPv4 address, or else the first IPv6 address with the zone that a link-local address needs.
func preferredHost(_ addresses: [Data]) -> String? {
    func text(_ family: Int32) -> String? {
        for address in addresses {
            let host: String? = address.withUnsafeBytes { bytes in
                guard bytes.count >= MemoryLayout<sockaddr>.size, let pointer = bytes.bindMemory(to: sockaddr.self).baseAddress,
                      Int32(pointer.pointee.sa_family) == family else { return nil }
                var buffer = [CChar](repeating: 0, count: Int(NI_MAXHOST))
                guard getnameinfo(pointer, socklen_t(bytes.count), &buffer, socklen_t(buffer.count), nil, 0, NI_NUMERICHOST) == 0 else { return nil }
                return String(cString: buffer)
            }
            if let host { return host }
        }
        return nil
    }
    return text(AF_INET) ?? text(AF_INET6)
}
