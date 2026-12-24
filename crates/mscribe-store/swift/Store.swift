// mscribe's tips, through StoreKit. Called from src/lib.rs, which describes
// what each function promises. Replies are JSON, one per call.

import Foundation
import StoreKit

typealias Reply = @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>) -> Void

/// Rust's reply function and its context, called exactly once.
/// `@unchecked Sendable`: Rust's side may be called on any thread.
private struct Caller: @unchecked Sendable {
    let context: UnsafeMutableRawPointer?
    let reply: Reply

    func send(_ answer: Answer) {
        let json = (try? JSONEncoder().encode(answer)).flatMap { String(data: $0, encoding: .utf8) }
        (json ?? #"{"outcome":"failed"}"#).withCString { reply(context, $0) }
    }
}

private struct Tip: Encodable {
    let id: String
    let name: String
    let price: String
}

private struct Answer: Encodable {
    var outcome: String
    var tips: [Tip] = []
    var error: String? = nil
}

@_cdecl("mscribe_store_load")
func load(_ ids: UnsafePointer<CChar>, _ context: UnsafeMutableRawPointer?, _ reply: @escaping Reply) {
    let ids = String(cString: ids).split(separator: "\n").map(String.init)
    let caller = Caller(context: context, reply: reply)
    Task {
        do {
            let products = try await Product.products(for: ids)
            let tips = products.filter { $0.type == .consumable }
                .map { Tip(id: $0.id, name: $0.displayName, price: $0.displayPrice) }
            caller.send(Answer(outcome: "loaded", tips: tips))
        } catch {
            caller.send(Answer(outcome: "failed", error: error.localizedDescription))
        }
    }
}

@_cdecl("mscribe_store_buy")
func buy(_ id: UnsafePointer<CChar>, _ context: UnsafeMutableRawPointer?, _ reply: @escaping Reply) {
    let id = String(cString: id)
    let caller = Caller(context: context, reply: reply)
    Task { @MainActor in
        do {
            guard AppStore.canMakePayments else {
                caller.send(Answer(outcome: "failed", error: "purchases aren't allowed on this Mac"))
                return
            }
            guard let product = try await Product.products(for: [id]).first else {
                caller.send(Answer(outcome: "failed", error: "the App Store doesn't have it"))
                return
            }
            switch try await product.purchase() {
            case .success(.verified(let transaction)):
                // Nothing to deliver: a tip unlocks nothing.
                await transaction.finish()
                caller.send(Answer(outcome: "thanks"))
            case .success(.unverified):
                // Paid, as far as the App Store says, but its signature
                // didn't check out here.
                caller.send(Answer(outcome: "unconfirmed"))
            case .userCancelled:
                caller.send(Answer(outcome: "cancelled"))
            case .pending:
                caller.send(Answer(outcome: "pending"))
            @unknown default:
                caller.send(Answer(outcome: "failed"))
            }
        } catch StoreKitError.userCancelled {
            caller.send(Answer(outcome: "cancelled"))
        } catch {
            caller.send(Answer(outcome: "failed", error: error.localizedDescription))
        }
    }
}

@_cdecl("mscribe_store_finish_transactions")
func finishTransactions() {
    // Left unfinished last time. `updates` should bring these too, but some
    // developers report it doesn't always.
    Task.detached {
        for await case .verified(let transaction) in Transaction.unfinished {
            await transaction.finish()
        }
    }
    Task.detached {
        for await case .verified(let transaction) in Transaction.updates {
            await transaction.finish()
        }
    }
}
