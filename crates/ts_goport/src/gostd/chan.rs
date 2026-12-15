//! Channels with the API of `std::sync::mpsc`.
//!
//! PORT: a channel of std has its own lock-free queue for each message type,
//! about 13 KB of code for each. Here a message is a box, and one queue with
//! a lock serves all types. A message of the port is a request, a file or a
//! job, so the box and the lock cost nothing that counts. `sync_channel(0)`
//! is not supported.

use std::any::Any;
use std::cell::Cell;
use std::collections::VecDeque;
use std::marker::PhantomData;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub use std::sync::mpsc::{RecvError, RecvTimeoutError, SendError, TryRecvError, TrySendError};

type Message = Box<dyn Any + Send>;

struct Queue {
    state: Mutex<State>,
    /// A message came, or the last sender went. The receiver waits here.
    ready: Condvar,
    /// A message left the full queue, or the receiver went.
    room: Condvar,
}

struct State {
    messages: VecDeque<Message>,
    /// The most messages that wait at once.
    bound: usize,
    senders: usize,
    /// The senders that wait for `room`.
    senders_wait: usize,
    receiver_waits: bool,
    receiver_gone: bool,
}

/// How long `Queue::receive` waits for a message.
enum Wait {
    No,
    Until(Instant),
    Forever,
}

/// Why `Queue::send` gives a message back.
enum Unsent {
    Full(Message),
    Disconnected(Message),
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, message: Message, wait: bool) -> Result<(), Unsent> {
        let mut state = self.lock();
        while !state.receiver_gone && state.messages.len() >= state.bound {
            if !wait {
                return Err(Unsent::Full(message));
            }
            state.senders_wait += 1;
            state = self
                .room
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            state.senders_wait -= 1;
        }
        if state.receiver_gone {
            return Err(Unsent::Disconnected(message));
        }
        state.messages.push_back(message);
        let wake = state.receiver_waits;
        drop(state);
        if wake {
            self.ready.notify_one();
        }
        Ok(())
    }

    fn receive(&self, wait: Wait) -> Result<Message, RecvTimeoutError> {
        let mut state = self.lock();
        loop {
            if let Some(message) = state.messages.pop_front() {
                let wake = state.senders_wait > 0;
                drop(state);
                if wake {
                    self.room.notify_one();
                }
                return Ok(message);
            }
            if state.senders == 0 {
                return Err(RecvTimeoutError::Disconnected);
            }
            let left = match wait {
                Wait::No => Some(Duration::ZERO),
                Wait::Until(end) => Some(end.saturating_duration_since(Instant::now())),
                Wait::Forever => None,
            };
            if left == Some(Duration::ZERO) {
                return Err(RecvTimeoutError::Timeout);
            }
            state.receiver_waits = true;
            state = match left {
                None => self
                    .ready
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(left) => {
                    let waited = self.ready.wait_timeout(state, left);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
            };
            state.receiver_waits = false;
        }
    }

    fn add_sender(&self) {
        self.lock().senders += 1;
    }

    fn remove_sender(&self) {
        let mut state = self.lock();
        state.senders -= 1;
        if state.senders == 0 && state.receiver_waits {
            self.ready.notify_one();
        }
    }

    fn remove_receiver(&self) {
        let mut state = self.lock();
        state.receiver_gone = true;
        let messages = std::mem::take(&mut state.messages);
        drop(state);
        self.room.notify_all();
        drop(messages);
    }
}

fn typed<T: 'static>(message: Message) -> T {
    *message
        .downcast()
        .expect("each message of a channel has its type")
}

/// The sending half of `channel`.
pub struct Sender<T> {
    queue: Arc<Queue>,
    message: PhantomData<fn(T) -> T>,
}

/// The sending half of `sync_channel`.
pub struct SyncSender<T>(Sender<T>);

/// The receiving half. It is not `Sync`: one thread at a time receives.
pub struct Receiver<T> {
    queue: Arc<Queue>,
    message: PhantomData<(fn(T) -> T, Cell<()>)>,
}

fn with_bound<T>(bound: usize) -> (Sender<T>, Receiver<T>) {
    let queue = Arc::new(Queue {
        state: Mutex::new(State {
            messages: VecDeque::new(),
            bound,
            senders: 1,
            senders_wait: 0,
            receiver_waits: false,
            receiver_gone: false,
        }),
        ready: Condvar::new(),
        room: Condvar::new(),
    });
    let sender = Sender {
        queue: Arc::clone(&queue),
        message: PhantomData,
    };
    let receiver = Receiver {
        queue,
        message: PhantomData,
    };
    (sender, receiver)
}

/// A channel with no limit: `send` never waits.
#[must_use]
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    with_bound(usize::MAX)
}

/// A channel for at most `bound` messages, at least 1.
#[must_use]
pub fn sync_channel<T>(bound: usize) -> (SyncSender<T>, Receiver<T>) {
    assert_ne!(bound, 0, "a channel with no buffer is not supported");
    let (sender, receiver) = with_bound(bound);
    (SyncSender(sender), receiver)
}

impl<T: Send + 'static> Sender<T> {
    pub fn send(&self, message: T) -> Result<(), SendError<T>> {
        self.queue
            .send(Box::new(message), true)
            .map_err(|(Unsent::Full(m) | Unsent::Disconnected(m))| SendError(typed(m)))
    }
}

impl<T: Send + 'static> SyncSender<T> {
    pub fn send(&self, message: T) -> Result<(), SendError<T>> {
        self.0.send(message)
    }

    pub fn try_send(&self, message: T) -> Result<(), TrySendError<T>> {
        self.0
            .queue
            .send(Box::new(message), false)
            .map_err(|unsent| match unsent {
                Unsent::Full(m) => TrySendError::Full(typed(m)),
                Unsent::Disconnected(m) => TrySendError::Disconnected(typed(m)),
            })
    }
}

impl<T: 'static> Receiver<T> {
    pub fn recv(&self) -> Result<T, RecvError> {
        match self.queue.receive(Wait::Forever) {
            Ok(message) => Ok(typed(message)),
            Err(_) => Err(RecvError),
        }
    }

    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        match self.queue.receive(Wait::No) {
            Ok(message) => Ok(typed(message)),
            Err(RecvTimeoutError::Timeout) => Err(TryRecvError::Empty),
            Err(RecvTimeoutError::Disconnected) => Err(TryRecvError::Disconnected),
        }
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<T, RecvTimeoutError> {
        let wait = match Instant::now().checked_add(timeout) {
            Some(end) => Wait::Until(end),
            None => Wait::Forever,
        };
        self.queue.receive(wait).map(typed)
    }

    /// The messages until the last sender goes.
    pub fn iter(&self) -> impl Iterator<Item = T> + '_ {
        std::iter::from_fn(|| self.recv().ok())
    }

    /// The messages that are in the queue now.
    pub fn try_iter(&self) -> impl Iterator<Item = T> + '_ {
        std::iter::from_fn(|| self.try_recv().ok())
    }
}

/// The messages of a `Receiver` until the last sender goes.
pub struct IntoIter<T>(Receiver<T>);

impl<T: 'static> Iterator for IntoIter<T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        self.0.recv().ok()
    }
}

impl<T: 'static> IntoIterator for Receiver<T> {
    type Item = T;
    type IntoIter = IntoIter<T>;

    fn into_iter(self) -> IntoIter<T> {
        IntoIter(self)
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        self.queue.add_sender();
        Sender {
            queue: Arc::clone(&self.queue),
            message: PhantomData,
        }
    }
}

impl<T> Clone for SyncSender<T> {
    fn clone(&self) -> Self {
        SyncSender(self.0.clone())
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        self.queue.remove_sender();
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.queue.remove_receiver();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn channels_keep_order_and_end_with_the_last_sender() {
        let (sender, receiver) = channel();
        assert_eq!(receiver.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(
            receiver.recv_timeout(Duration::from_millis(1)),
            Err(RecvTimeoutError::Timeout)
        );
        thread::scope(|scope| {
            for t in 0..4 {
                let sender = sender.clone();
                scope.spawn(move || (0..1000).for_each(|i| sender.send((t, i)).unwrap()));
            }
            drop(sender);
            let mut next = [0; 4];
            for (t, i) in receiver.iter() {
                assert_eq!(i, next[t]);
                next[t] += 1;
            }
            assert_eq!(next, [1000; 4]);
        });
        assert_eq!(receiver.recv(), Err(RecvError));
        assert_eq!(receiver.try_recv(), Err(TryRecvError::Disconnected));
    }

    #[test]
    fn a_bound_blocks_and_a_gone_receiver_gives_the_message_back() {
        let (sender, receiver) = sync_channel(1);
        sender.try_send("a".to_string()).unwrap();
        let full = sender.try_send("b".to_string());
        assert_eq!(full, Err(TrySendError::Full("b".to_string())));
        thread::scope(|scope| {
            let blocked = scope.spawn(|| ["b", "c", "d"].map(|m| sender.send(m.to_string())));
            assert_eq!(receiver.recv().unwrap(), "a");
            assert_eq!(receiver.recv().unwrap(), "b");
            drop(receiver);
            let results = blocked.join().unwrap();
            assert!(results[0].is_ok());
            assert_eq!(results[2], Err(SendError("d".to_string())));
        });
        assert_eq!(
            sender.try_send("e".to_string()),
            Err(TrySendError::Disconnected("e".to_string()))
        );
    }

    #[test]
    fn the_receiver_drops_the_messages_that_wait() {
        let (sender, receiver) = channel();
        let value = Arc::new(());
        sender.send(Arc::clone(&value)).unwrap();
        drop(receiver);
        assert_eq!(Arc::strong_count(&value), 1);
    }
}
