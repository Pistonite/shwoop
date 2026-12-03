import { StatusBar } from "./status_bar.ts";
import { StateTracker } from "./tracker.ts";
import { startWebsocketSession } from "./websocket.ts";
import { Frame } from "./frame.ts";
import { FrameMgr } from "./frame_mgr.ts";
import { displayMs } from "./util.ts";

const main = async () => {
    const initialPathname = location.pathname + location.search + location.hash;
    // initialize the status bar
    const status = new StatusBar();

    const frameManagerPromise = (async () => {
        let tracker: StateTracker | undefined;
        if (status.isStateTrackingEnabled()) {
            // enable tracking on the top document
            const t = new StateTracker(status, Frame.thisDocument(), undefined);
            if (await t.start()) {
                tracker = t;
            }
        }

        return new FrameMgr(status, initialPathname, tracker);
    })();

    startWebsocketSession(`ws://${location.host}/`, status, async (startTime) => {
        if (!status.isHotReloadEnabled()) {
            location.reload();
            return;
        }
        const ok = await (await frameManagerPromise).reload();
        if (!ok) {
            return;
        }
        const elapsed = Math.floor(performance.now() - startTime);
        status.updateBaseOnly("green", "connected");
        status.toast("green", `reloaded in ${displayMs(elapsed)}`);
    });

    status.updatePerfNumber("page-load", performance.now());
};

void main();
