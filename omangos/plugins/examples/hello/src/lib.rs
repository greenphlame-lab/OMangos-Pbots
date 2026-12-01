//! The whole boilerplate of a `#[plugin]`: a `Default` type and a `Script` impl. The macro
//! generates the `Guest` shim, the singleton, the registrations, and the export.

use mangos_plugin_sdk::prelude::*;

#[derive(Default)]
struct Hello;

// `creature_gossip = 6` routes gossip for creature entry 6 (Kobold Vermin, an existing NPC) to
// this plugin's `on_gossip_hello`.
#[plugin(creature_gossip = 6)]
impl Script for Hello {
    fn on_login(&mut self, ctx: &mut EventCtx) -> bool {
        // Goes to the *server* log (one `tracing` line, tagged `plugin="hello"`); `send_message`
        // goes to the *player's* chat. The two are independent.
        log::info(&format!("player {} logged in", ctx.player().guid()));
        ctx.player().send_message("Hello from a WASM plugin!");
        true
    }

    fn on_gossip_hello(&mut self, ctx: &mut GossipCtx) {
        GossipMenu::new(0)
            .item(Icon::Chat, "Hello!", 1, 1)
            .send(ctx.player(), ctx.source());
    }

    // `/ping [text]` — a name-keyed command. The macro lifts this out of the trait impl, routes
    // `/ping` here, and registers the verb. Returning false suppresses the core default.
    #[command("ping")]
    fn ping(&mut self, ctx: &mut EventCtx, args: &str) -> bool {
        ctx.player().send_message(&format!("pong: {args}"));
        false
    }
}
