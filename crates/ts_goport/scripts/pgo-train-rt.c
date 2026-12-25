// Linked into the two instrumented tsc of build-release.sh, never into the shipped one (static musl Linux only). It takes
// away what differs between two equal runs: random numbers, the clock, the moment at which a timed wait ends, the order of the
// threads when the kernel lets one wait, and what the kernel says about the machine and the process.
// The linker option --wrap puts the __wrap_ functions in place of musl's (__real_).
#include <errno.h>
#include <limits.h>
#include <linux/futex.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#include <sched.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

#define SECOND 1000000000LL

int __real_open(const char *path, int flags, ...);
long __real_syscall(long n, ...);
ssize_t __real_read(int fd, void *buf, size_t len);
ssize_t __real_recv(int fd, void *buf, size_t len, int flags);
int __real_clock_gettime(clockid_t id, struct timespec *t);
int __real_sched_yield(void);
int __real_pthread_create(pthread_t *id, const pthread_attr_t *attr, void *(*run)(void *), void *arg);
int __real_pthread_join(pthread_t id, void **result);

// std seeds its hash maps from getrandom. The same bytes each time give the same map order.
long getrandom(void *buf, unsigned long len, unsigned flags) {
  (void)flags;
  for (unsigned long i = 0; i < len; i++) ((volatile unsigned char *)buf)[i] = 0x5a;
  return (long)len;
}

// Without fanotify the watcher uses inotify, which names a directory by a small number. fanotify names it by a file handle with
// a random number of the kernel in it, so the watcher's hash tables would differ.
int __wrap_fanotify_init(unsigned flags, unsigned event_flags) {
  (void)flags, (void)event_flags;
  errno = ENOSYS;
  return -1;
}

// No file of /proc and /sys is there. They name the process id, the control group, the CPUs, the memory and the ignored signals.
int __wrap_open(const char *path, int flags, ...) {
  va_list args;
  va_start(args, flags);
  int mode = va_arg(args, int);
  va_end(args);
  if (strncmp(path, "/proc/", 6) && strncmp(path, "/sys/", 5)) return __real_open(path, flags, mode);
  errno = ENOENT;
  return -1;
}

// All clocks: they start at 2100-01-01 (later than each file) and move one microsecond with each look.
static atomic_llong now = 4102444800 * SECOND;

int __wrap_clock_gettime(clockid_t id, struct timespec *t) {
  (void)id;
  long long ns = atomic_fetch_add(&now, 1000);
  *t = (struct timespec){ns / SECOND, ns % SECOND};
  return 0;
}

// pgo-train.sh gives all threads one CPU and the FIFO scheduler, so a thread runs until it waits. But it also waits in mmap,
// munmap and madvise while another process reads its /proc/<pid>/maps. The next thread would go on then, and all work after it
// would have another order. So a thread runs only when it has the turn, and it keeps the turn while the kernel lets it wait.
// The turn goes in the order of the tickets. A thread takes one when it is made or woken. The first thread has ticket 0.
static atomic_uint turn, tickets = 1;
// Only with PGO_TURNS. The threads of a watch run and of an editor session wait for other processes, in system calls that are
// not here.
static int turns;
__attribute__((constructor)) static void set_turns(void) { turns = getenv("PGO_TURNS") != 0; }

static void await(unsigned ticket) {
  for (unsigned other; turns && (other = turn) != ticket;)
    __real_syscall(SYS_futex, &turn, FUTEX_WAIT_BITSET_PRIVATE, other, 0, 0, 1u << ticket % 32);
}

// For a thread that no other one woke: it gets the turn when nobody has it or waits for it.
static void await_idle(void) {
  while (turns) {
    unsigned last = turn, next = last;
    if (atomic_compare_exchange_strong(&tickets, &next, last + 1)) return;
    __real_syscall(SYS_futex, &turn, FUTEX_WAIT_BITSET_PRIVATE, last, 0, 0, ~0);
  }
}

static void end_turn(void) {
  if (!turns) return;
  unsigned next = ++turn;
  __real_syscall(SYS_futex, &turn, FUTEX_WAKE_BITSET_PRIVATE, INT_MAX, 0, 0, next == tickets ? ~0u : 1u << next % 32);
}

// The others go first. The yield lets a woken thread take its ticket before this one.
int __wrap_sched_yield(void) {
  __real_sched_yield();
  unsigned ticket = tickets++;
  end_turn();
  await(ticket);
  return 0;
}

struct thread {
  struct thread *next;
  pthread_t id;
  void *(*run)(void *);
  void *arg;
  unsigned ticket;
  int rounds, ended;
};
static struct thread *threads;
static pthread_key_t end_key;

// The end of a thread, after its destructors. musl calls them in some rounds, and this one is set again until the last.
static void end_thread(void *arg) {
  struct thread *t = arg;
  if (++t->rounds < PTHREAD_DESTRUCTOR_ITERATIONS) {
    pthread_setspecific(end_key, t);
    return;
  }
  t->ended = 1;
  __real_syscall(SYS_futex, &t->ended, FUTEX_WAKE_PRIVATE, INT_MAX);
  __real_sched_yield();
  end_turn();
}

static void *run_thread(void *arg) {
  struct thread *t = arg;
  await(t->ticket);
  pthread_setspecific(end_key, t);
  return t->run(t->arg);
}

int __wrap_pthread_create(pthread_t *id, const pthread_attr_t *attr, void *(*run)(void *), void *arg) {
  if (!turns) return __real_pthread_create(id, attr, run, arg);
  if (!threads) pthread_key_create(&end_key, end_thread);
  struct thread *t = malloc(sizeof *t);
  *t = (struct thread){threads, 0, run, arg, tickets++, 0, 0};
  if (__real_pthread_create(&t->id, attr, run_thread, t)) abort();
  threads = t;
  *id = t->id;
  return 0;
}

int __wrap_pthread_join(pthread_t id, void **result) {
  struct thread *t = threads;
  while (t && t->id != id) t = t->next;
  if (t && !t->ended) {
    end_turn();
    while (!*(volatile int *)&t->ended) __real_syscall(SYS_futex, &t->ended, FUTEX_WAIT_PRIVATE, 0, 0);
    await(tickets++);
  }
  return __real_pthread_join(id, result);
}

// The first thread waits here for a signal.
ssize_t __wrap_recv(int fd, void *buf, size_t len, int flags) {
  end_turn();
  ssize_t r = __real_recv(fd, buf, len, flags);
  int error = errno;
  await_idle();
  errno = error;
  return r;
}

// Without this and the yield after a wake, the main thread would parse all files before a parse worker starts, and the code of
// the workers would look cold.
ssize_t __wrap_read(int fd, void *buf, size_t len) {
  ssize_t r = __real_read(fd, buf, len);
  __wrap_sched_yield();
  return r;
}

// std's futex calls. A wait with an end takes as long as it asks for. But the thread gets the lowest priority for it, so it goes
// on when no other thread can run, and never in the middle of their work.
long __wrap_syscall(long n, ...) {
  long a[6];
  va_list args;
  va_start(args, n);
  for (int i = 0; i < 6; i++) a[i] = va_arg(args, long);
  va_end(args);
  int op = n == SYS_futex ? a[1] & FUTEX_CMD_MASK : -1;
  const struct timespec *until = (void *)a[3];
  if (op != FUTEX_WAIT_BITSET || !until) {
    if (op == FUTEX_WAIT_BITSET) end_turn();
    long r = __real_syscall(n, a[0], a[1], a[2], a[3], a[4], a[5]);
    int error = errno;
    if (op == FUTEX_WAIT_BITSET) await(tickets++);
    if (op == FUTEX_WAKE) __wrap_sched_yield();
    errno = error;
    return r;
  }
  long long end = until->tv_sec * SECOND + until->tv_nsec, left = end > now ? end - now : 0;
  struct timespec real;
  __real_clock_gettime(CLOCK_MONOTONIC, &real);
  left += real.tv_nsec;
  real = (struct timespec){real.tv_sec + left / SECOND, left % SECOND};
  struct sched_param low = {1}, high;
  __real_syscall(SYS_sched_getparam, 0, &high);
  __real_syscall(SYS_sched_setparam, 0, &low);
  end_turn();
  long r = __real_syscall(n, a[0], a[1], a[2], &real, a[4], a[5]);
  int error = errno;
  await_idle();
  __real_syscall(SYS_sched_setparam, 0, &high);
  errno = error;
  // A wake that came after the end, but before this thread could go on, counts too.
  if (*(volatile int *)a[0] != (int)a[2]) return 0;
  if (r < 0 && now < end) now = end;
  return r;
}

// std's sleep
int __wrap_clock_nanosleep(clockid_t id, int flags, const struct timespec *t, struct timespec *rest) {
  (void)id, (void)flags, (void)rest;
  int word = 0;
  long long end = now + t->tv_sec * SECOND + t->tv_nsec;
  struct timespec until = {end / SECOND, end % SECOND};
  __wrap_syscall(SYS_futex, &word, FUTEX_WAIT_BITSET | FUTEX_PRIVATE_FLAG, 0, &until, 0, -1);
  return 0;
}

// The signal that stops the watch run ends the process (ts#64085). Such a process runs no exit handlers, and LLVM writes the
// counts in one.
int __wrap_raise(int sig) { exit(128 + sig); }

#ifdef CONTEXT_SENSITIVE
// The header of a raw profile: version 10 (LLVM 22), the counters are in the IR (bit 56), after the inliner (bit 57).
// clang defines this variable for its context sensitive builds; rustc does not know them.
unsigned long long __llvm_profile_raw_version = 10 | 1ull << 56 | 1ull << 57;
#endif
