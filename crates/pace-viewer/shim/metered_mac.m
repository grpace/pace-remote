// Whether macOS counts this computer's connection as one to spare: the
// network path's "expensive" flag (cellular, a phone's hotspot) or its
// "constrained" one (Low Data Mode), as the iPhone app reads them.
//
// One path monitor runs for the life of the process, started by the first
// question; the system calls it when the path changes, so an answer is a
// read of what it last said.

#import <Foundation/Foundation.h>
#import <Network/Network.h>

#include <stdatomic.h>

// -1 until the system has said, then 0 or 1.
static _Atomic int pace_metered = -1;

// 1 when the path is metered, 0 when it is not, -1 when the system has not
// answered within a second of the first question.
int pace_path_metered(void) {
    static dispatch_once_t once;
    static dispatch_semaphore_t answered;
    dispatch_once(&once, ^{
        answered = dispatch_semaphore_create(0);
        nw_path_monitor_t monitor = nw_path_monitor_create();
        nw_path_monitor_set_queue(monitor, dispatch_get_global_queue(QOS_CLASS_UTILITY, 0));
        nw_path_monitor_set_update_handler(monitor, ^(nw_path_t path) {
            int now = nw_path_is_expensive(path) || nw_path_is_constrained(path);
            if (atomic_exchange(&pace_metered, now) < 0) dispatch_semaphore_signal(answered);
        });
        nw_path_monitor_start(monitor);
        // Never canceled: the handler's block keeps nothing but statics,
        // and the monitor lives as long as the process.
        (void)CFBridgingRetain(monitor);
    });
    if (atomic_load(&pace_metered) < 0) {
        // The first answer comes at once; a second is far longer.
        if (dispatch_semaphore_wait(answered, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC)) == 0) {
            // For anyone else who asked before it came.
            dispatch_semaphore_signal(answered);
        }
    }
    return atomic_load(&pace_metered);
}
