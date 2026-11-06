// Bound slow IPC to one active request and one replaceable latest snapshot.
function createLatestDelivery(send, onError = () => {}) {
  let pending;
  let hasPending = false;
  let running = false;
  let disposed = false;
  async function drain() {
    if (running || disposed) return;
    running = true;
    try {
      while (hasPending && !disposed) {
        const value = pending;
        pending = undefined;
        hasPending = false;
        try { await send(value); } catch (error) { onError(error); }
      }
    } finally { running = false; }
  }
  return {
    push(value) {
      if (disposed) return;
      pending = value;
      hasPending = true;
      void drain();
    },
    dispose() { disposed = true; hasPending = false; pending = undefined; },
  };
}

export { createLatestDelivery };
