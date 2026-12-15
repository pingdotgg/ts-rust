//! The channels of `std::sync::mpsc` with one machine code copy for all
//! message types.
//!
//! std makes a copy of its three queues for each message type: 60 types took
//! 200 KB. Here a message is a `Box`, and `Core` knows only its pointer. The
//! typed `Sender` and `Receiver` put a value in a box and take it out again.
//! The behavior is the one of std. The error types are the ones of std too.
//! One difference: a bound of 0 (the sender waits for the receiver) is not
//! there, because nothing uses it.

// As in `heap.rs`.
#![allow(clippy::missing_panics_doc, clippy::missing_errors_doc)]

use std::collections::VecDeque;
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub use std::sync::mpsc::{RecvError, RecvTimeoutError, SendError, TryRecvError, TrySendError};

/// A message: a `Box<T>` without its type.
type Message = NonNull<()>;

struct Core {
    state: Mutex<State>,
    /// `send` waits while the queue has this many messages.
    bound: usize,
    /// There is a message, or no sender.
    message: Condvar,
    /// There is room, or no receiver.
    room: Condvar,
}

struct State {
    queue: VecDeque<Message>,
    senders: usize,
    /// The receiver is not dropped.
    receiver: bool,
    /// The receiver waits on `message`. A notify is a system call, so a
    /// sender does it only then.
    receiver_waits: bool,
    /// The senders that wait on `room`.
    senders_wait: usize,
}

/// Why `send` did not take the message.
enum NotSent {
    Full,
    NoReceiver,
}

/// How long `receive` waits for a message.
enum Wait {
    No,
    Until(Instant),
    Forever,
}

impl Core {
    /// A lock is never held while other code runs, so a poisoned one is good.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, message: Message, wait: bool) -> Result<(), NotSent> {
        let mut state = self.lock();
        while state.receiver && state.queue.len() >= self.bound {
            if !wait {
                return Err(NotSent::Full);
            }
            state.senders_wait += 1;
            state = self
                .room
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            state.senders_wait -= 1;
        }
        if !state.receiver {
            return Err(NotSent::NoReceiver);
        }
        state.queue.push_back(message);
        if std::mem::take(&mut state.receiver_waits) {
            drop(state);
            self.message.notify_one();
        }
        Ok(())
    }

    fn receive(&self, wait: &Wait) -> Result<Message, RecvTimeoutError> {
        let mut state = self.lock();
        loop {
            if let Some(message) = state.queue.pop_front() {
                if state.senders_wait != 0 {
                    drop(state);
                    self.room.notify_one();
                }
                return Ok(message);
            }
            if state.senders == 0 {
                return Err(RecvTimeoutError::Disconnected);
            }
            let left = match wait {
                Wait::No => return Err(RecvTimeoutError::Timeout),
                Wait::Until(end) => match end.checked_duration_since(Instant::now()) {
                    None | Some(Duration::ZERO) => return Err(RecvTimeoutError::Timeout),
                    left => left,
                },
                Wait::Forever => None,
            };
            state.receiver_waits = true;
            state = if let Some(left) = left {
                let woken = self.message.wait_timeout(state, left);
                woken.unwrap_or_else(PoisonError::into_inner).0
            } else {
                let woken = self.message.wait(state);
                woken.unwrap_or_else(PoisonError::into_inner)
            };
            state.receiver_waits = false;
        }
    }

    fn drop_sender(&self) {
        let mut state = self.lock();
        state.senders -= 1;
        if state.senders == 0 && std::mem::take(&mut state.receiver_waits) {
            drop(state);
            self.message.notify_one();
        }
    }

    /// Gives the messages that nobody receives.
    fn drop_receiver(&self) -> VecDeque<Message> {
        let mut state = self.lock();
        state.receiver = false;
        let rest = std::mem::take(&mut state.queue);
        drop(state);
        self.room.notify_all();
        rest
    }
}

#[inline]
fn close<T>(value: T) -> Message {
    NonNull::from(Box::leak(Box::new(value))).cast()
}

/// Takes the value out of its box.
///
/// # Safety
///
/// `message` is from `close::<T>` and is opened once.
#[inline]
#[allow(unsafe_code)]
unsafe fn open<T>(message: Message) -> T {
    // SAFETY: the contract of this function.
    unsafe { *Box::from_raw(message.cast::<T>().as_ptr()) }
}

/// Sends messages. A clone sends to the same receiver.
pub struct Sender<T> {
    core: Arc<Core>,
    /// A sender takes a `T`. With `PhantomData<T>` a `Sender<&'static str>` would be a
    /// `Sender<&'a str>` too, and the receiver would get a text that is gone.
    message: PhantomData<fn(T)>,
}

/// The sender of a channel with a bound.
pub type SyncSender<T> = Sender<T>;

/// Receives the messages, in the order of the sends.
pub struct Receiver<T> {
    core: Arc<Core>,
    message: PhantomData<T>,
}

// SAFETY: a message moves from one thread to another, so `T` is `Send`. No
// `&T` is shared. `Core` is a mutex and two condition variables around the
// pointers of the messages.
#[allow(unsafe_code)]
unsafe impl<T: Send> Send for Sender<T> {}
// SAFETY: as above.
#[allow(unsafe_code)]
unsafe impl<T: Send> Sync for Sender<T> {}
// SAFETY: as above.
#[allow(unsafe_code)]
unsafe impl<T: Send> Send for Receiver<T> {}

/// A channel in which `send` never waits.
#[must_use]
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    sync_channel(usize::MAX)
}

/// A channel in which `send` waits while `bound` messages are in the queue.
#[must_use]
pub fn sync_channel<T>(bound: usize) -> (SyncSender<T>, Receiver<T>) {
    let core = new_core(bound);
    let sender = Sender {
        core: Arc::clone(&core),
        message: PhantomData,
    };
    let receiver = Receiver {
        core,
        message: PhantomData,
    };
    (sender, receiver)
}

// The two ends decide which threads can have the messages.
#[allow(clippy::arc_with_non_send_sync)]
fn new_core(bound: usize) -> Arc<Core> {
    assert!(bound != 0, "a channel has room for one message or more");
    Arc::new(Core {
        state: Mutex::new(State {
            queue: VecDeque::new(),
            senders: 1,
            receiver: true,
            receiver_waits: false,
            senders_wait: 0,
        }),
        bound,
        message: Condvar::new(),
        room: Condvar::new(),
    })
}

impl<T> Sender<T> {
    /// Waits for room. The error has the message when there is no receiver.
    pub fn send(&self, value: T) -> Result<(), SendError<T>> {
        let message = close(value);
        self.core.send(message, true).map_err(|_| {
            // SAFETY: the message is not in the queue.
            #[allow(unsafe_code)]
            SendError(unsafe { open(message) })
        })
    }

    /// Does not wait for room.
    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        let message = close(value);
        self.core.send(message, false).map_err(|error| {
            // SAFETY: as in `send`.
            #[allow(unsafe_code)]
            let value = unsafe { open(message) };
            match error {
                NotSent::Full => TrySendError::Full(value),
                NotSent::NoReceiver => TrySendError::Disconnected(value),
            }
        })
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        self.core.lock().senders += 1;
        Self {
            core: Arc::clone(&self.core),
            message: PhantomData,
        }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        self.core.drop_sender();
    }
}

impl<T> Receiver<T> {
    fn receive(&self, wait: &Wait) -> Result<T, RecvTimeoutError> {
        let message = self.core.receive(wait)?;
        // SAFETY: the message is no longer in the queue. `T` is the type of
        // the senders of this channel.
        #[allow(unsafe_code)]
        Ok(unsafe { open(message) })
    }

    /// Waits for a message. An error when there is no message and no sender.
    pub fn recv(&self) -> Result<T, RecvError> {
        self.receive(&Wait::Forever).map_err(|_| RecvError)
    }

    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        self.receive(&Wait::No).map_err(|error| match error {
            RecvTimeoutError::Timeout => TryRecvError::Empty,
            RecvTimeoutError::Disconnected => TryRecvError::Disconnected,
        })
    }

    pub fn recv_timeout(&self, time: Duration) -> Result<T, RecvTimeoutError> {
        let end = Instant::now().checked_add(time);
        self.receive(&end.map_or(Wait::Forever, Wait::Until))
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        for message in self.core.drop_receiver() {
            // SAFETY: as in `receive`.
            #[allow(unsafe_code)]
            drop(unsafe { open::<T>(message) });
        }
    }
}

/// The messages until there is no sender.
pub struct IntoIter<T>(Receiver<T>);

impl<T> Iterator for IntoIter<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        self.0.recv().ok()
    }
}

impl<T> IntoIterator for Receiver<T> {
    type Item = T;
    type IntoIter = IntoIter<T>;
    fn into_iter(self) -> IntoIter<T> {
        IntoIter(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    /// Compiles only when the compiler checks how long a message lives: see `Sender::message`.
    fn _longer(sender: Sender<&str>) -> Sender<&'static str> {
        sender
    }

    #[test]
    fn messages_arrive_in_order_and_ends_are_seen() {
        let (send, receive) = channel::<String>();
        assert_eq!(receive.try_recv(), Err(TryRecvError::Empty));
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let send = send.clone();
                thread::spawn(move || {
                    for i in 0..200 {
                        send.send(format!("{t} {i}")).unwrap();
                    }
                })
            })
            .collect();
        drop(send);
        let mut next = [0; 4];
        while let Ok(text) = receive.recv() {
            let (t, i) = text.split_once(' ').unwrap();
            let t: usize = t.parse().unwrap();
            assert_eq!(i.parse(), Ok(next[t]));
            next[t] += 1;
        }
        assert_eq!(next, [200; 4]);
        assert_eq!(receive.try_recv(), Err(TryRecvError::Disconnected));
        for thread in threads {
            thread.join().unwrap();
        }
    }

    #[test]
    fn a_bound_makes_the_sender_wait() {
        let (send, receive) = sync_channel(2);
        send.send(1).unwrap();
        send.try_send(2).unwrap();
        assert_eq!(send.try_send(3), Err(TrySendError::Full(3)));
        let senders: Vec<_> = (3..6)
            .map(|i| {
                let send = send.clone();
                thread::spawn(move || send.send(i))
            })
            .collect();
        let mut all: Vec<i32> = (0..5).map(|_| receive.recv().unwrap()).collect();
        all[2..].sort_unstable();
        assert_eq!(all, [1, 2, 3, 4, 5]);
        for sender in senders {
            sender.join().unwrap().unwrap();
        }
        // A sender that waits for room sees that the receiver is gone.
        send.send(6).unwrap();
        send.send(7).unwrap();
        let waits = thread::spawn(move || (send.send(8), send.try_send(9)));
        thread::sleep(Duration::from_millis(20));
        drop(receive);
        let gone = (Err(SendError(8)), Err(TrySendError::Disconnected(9)));
        assert_eq!(waits.join().unwrap(), gone);
    }

    #[test]
    fn a_timeout_ends_the_wait_and_drops_free_the_messages() {
        let (send, receive) = channel::<Arc<()>>();
        let timeout = receive.recv_timeout(Duration::from_millis(5));
        assert_eq!(timeout, Err(RecvTimeoutError::Timeout));
        let value = Arc::new(());
        let late = thread::spawn({
            let (send, value) = (send.clone(), value.clone());
            move || {
                thread::sleep(Duration::from_millis(5));
                send.send(value).unwrap();
            }
        });
        assert!(receive.recv_timeout(Duration::from_secs(60)).is_ok());
        late.join().unwrap();
        send.send(value.clone()).unwrap();
        send.send(value.clone()).unwrap();
        assert!(receive.try_recv().is_ok());
        assert_eq!(Arc::strong_count(&value), 2);
        drop(receive);
        assert_eq!(Arc::strong_count(&value), 1);
        assert_eq!(send.send(value.clone()), Err(SendError(value)));
    }
}
