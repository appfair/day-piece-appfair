// Copyright © The Daybrite Project
// SPDX-License-Identifier: GPL-2.0-or-later

#if canImport(MarketplaceKit) && !targetEnvironment(macCatalyst)
import Foundation
import MarketplaceKit
#endif

@_cdecl("day_appfair_check_marketplace")
public func dayAppFairCheckMarketplace(_ confirmed: @escaping @convention(c) () -> Void) {
    #if canImport(MarketplaceKit) && !targetEnvironment(macCatalyst)
    if #available(iOS 17.4, *), !ProcessInfo.processInfo.isiOSAppOnMac {
        Task {
            if case .marketplace = try? await AppDistributor.current {
                await MainActor.run { confirmed() }
            }
        }
    }
    #endif
}
