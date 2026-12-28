//! The driver for virtio disks. It handles one request at a time, and waits for
//! the disk with interrupts off.

use core::array;
use core::mem::offset_of;
use core::sync::atomic::{Ordering, fence};

use abi::Errno;
use kernel_core::block_device::{BLOCK_SIZE, Block, BlockDevice, BlockIndex};

use super::SetupError;
use super::transport::{
    Doorbell, QueueAddresses, Shared, Transport, Volatile, VolatileHalves, poll,
};
use crate::drivers::pci::{PciAddress, PciId};
use crate::mm::addr::{PAGE_SIZE, PhysAddr, phys_to_virt};
use crate::mm::frame::alloc_zeroed_frame;
use crate::println;
use crate::sync::{IrqSpinlock, Once};

/// Virtio disks. The first kind also works with drivers from before version 1
/// of the standard.
const DISK_IDS: [PciId; 2] = [
    PciId {
        vendor: 0x1AF4,
        device: 0x1001,
    },
    PciId {
        vendor: 0x1AF4,
        device: 0x1042,
    },
];

/// Disks take their requests from this queue.
const REQUEST_QUEUE: u16 = 0;

/// The parts of a request, which are the header, the block and the outcome.
const REQUEST_PARTS: usize = 3;

/// How many descriptors the queue has, which has to be a power of two.
const QUEUE_SIZE: usize = REQUEST_PARTS.next_power_of_two();

/// Another descriptor follows.
const DESCRIPTOR_CONTINUES: u16 = 1 << 0;
/// The device writes to the memory instead of reading it.
const DESCRIPTOR_FOR_DEVICE: u16 = 1 << 1;

/// The driver looks for used requests itself.
const NO_INTERRUPTS: u16 = 1;

const OUTCOME_OK: u8 = 0;
/// Not a value that the device writes.
const OUTCOME_PENDING: u8 = u8::MAX;

/// Memory that takes part in a request.
#[repr(C)]
#[derive(Clone, Copy)]
struct Descriptor {
    address: u64,
    length: u32,
    flags: u16,
    next: u16,
}

/// One direction of a queue.
#[repr(C)]
struct Ring<T> {
    flags: Volatile<u16>,
    /// How many entries were ever added, going back to 0 after `u16::MAX`.
    added: Volatile<u16>,
    entries: [Volatile<T>; QUEUE_SIZE],
    _event: Volatile<u16>,
}

/// A request that the device is done with.
#[repr(C)]
#[derive(Clone, Copy)]
struct UsedEntry {
    _first_descriptor: u32,
    _length: u32,
}

#[repr(u32)]
#[derive(Clone, Copy)]
enum Operation {
    Read = 0,
    Write = 1,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Header {
    operation: u32,
    reserved: u32,
    block: u64,
}

/// The memory with which the driver and the disk agree on requests.
#[repr(C)]
struct SharedPage {
    descriptors: [Volatile<Descriptor>; QUEUE_SIZE],
    available: Ring<u16>,
    used: Ring<UsedEntry>,
    header: Volatile<Header>,
    outcome: Volatile<u8>,
}

/// The blocks of a request. Single bytes, because a volatile copy of a whole
/// block compiles to an instruction for each byte.
type SharedBlocks = [Volatile<u8>; PAGE_SIZE];

/// How many blocks a request can have.
const REQUEST_BLOCKS: usize = PAGE_SIZE / BLOCK_SIZE;

const _: () = assert!(size_of::<SharedPage>() <= PAGE_SIZE);

/// The settings of a disk.
#[repr(C)]
struct DiskConfig {
    block_count: VolatileHalves,
}

/// The disk uses no memory and waits to be set up.
struct Reset;

/// The driver and the disk agreed on what both support.
struct Negotiated;

/// The disk takes requests.
struct Ready {
    /// Never freed, because a disk that stops answering may still use it.
    page: Shared<SharedPage>,
    page_start: PhysAddr,
    /// Never freed either.
    blocks: Shared<SharedBlocks>,
    blocks_start: PhysAddr,
    doorbell: Doorbell,
}

struct VirtioBlk<State> {
    transport: Transport,
    state: State,
}

/// Why a request did not work.
#[derive(Debug, PartialEq, Eq)]
enum RequestError {
    /// The disk refused it or could not carry it out.
    Failed,
    /// The disk does not answer, and may still use the shared page.
    TimedOut,
}

impl VirtioBlk<Reset> {
    fn new(address: PciAddress) -> Result<Self, SetupError> {
        let transport = Transport::new(address).ok_or(SetupError::MissingStructure)?;
        transport.reset()?;
        Ok(Self {
            transport,
            state: Reset,
        })
    }

    fn negotiate(self) -> Result<VirtioBlk<Negotiated>, SetupError> {
        self.transport.negotiate()?;
        Ok(VirtioBlk {
            transport: self.transport,
            state: Negotiated,
        })
    }
}

impl VirtioBlk<Negotiated> {
    fn start(self) -> Result<VirtioBlk<Ready>, SetupError> {
        let page_start = alloc_zeroed_frame().ok_or(SetupError::NoMemory)?;
        // SAFETY: a page of zeroes is a valid `SharedPage`, and it is never
        // freed.
        let page: Shared<SharedPage> = unsafe { Shared::at(phys_to_virt(page_start)) };
        page.available.flags.write(NO_INTERRUPTS);
        let blocks_start = alloc_zeroed_frame().ok_or(SetupError::NoMemory)?;
        // SAFETY: a page consists of this many bytes, and it is never freed.
        let blocks: Shared<SharedBlocks> = unsafe { Shared::at(phys_to_virt(blocks_start)) };

        let addresses = QueueAddresses {
            descriptors: page_start.offset(offset_of!(SharedPage, descriptors) as u64),
            available: page_start.offset(offset_of!(SharedPage, available) as u64),
            used: page_start.offset(offset_of!(SharedPage, used) as u64),
        };
        let doorbell = self
            .transport
            .add_queue(REQUEST_QUEUE, QUEUE_SIZE as u16, &addresses)?;
        self.transport.start();
        Ok(VirtioBlk {
            transport: self.transport,
            state: Ready {
                page,
                page_start,
                blocks,
                blocks_start,
                doorbell,
            },
        })
    }
}

impl VirtioBlk<Ready> {
    fn block_count(&self) -> u64 {
        // SAFETY: disks have these settings.
        unsafe {
            self.transport
                .read_device_config(|config: &DiskConfig| config.block_count.read())
        }
    }

    /// Fill `blocks`, of which there can be [`REQUEST_BLOCKS`].
    fn read(&self, first: BlockIndex, blocks: &mut [Block]) -> Result<(), RequestError> {
        let bytes = blocks.as_flattened_mut();
        self.request(Operation::Read, first, bytes.len())?;
        for (byte, shared) in bytes.iter_mut().zip(&*self.state.blocks) {
            *byte = shared.read();
        }
        Ok(())
    }

    /// Store `blocks`, of which there can be [`REQUEST_BLOCKS`].
    fn write(&self, first: BlockIndex, blocks: &[Block]) -> Result<(), RequestError> {
        let bytes = blocks.as_flattened();
        for (byte, shared) in bytes.iter().zip(&*self.state.blocks) {
            shared.write(*byte);
        }
        self.request(Operation::Write, first, bytes.len())
    }

    /// Have the disk move blocks to or from the shared memory.
    fn request(
        &self,
        operation: Operation,
        first: BlockIndex,
        size_bytes: usize,
    ) -> Result<(), RequestError> {
        let page = &self.state.page;
        page.header.write(Header {
            operation: operation as u32,
            reserved: 0,
            block: first.0,
        });
        page.outcome.write(OUTCOME_PENDING);
        let descriptors = self.describe(operation, size_bytes);
        for (slot, descriptor) in page.descriptors.iter().zip(descriptors) {
            slot.write(descriptor);
        }

        let used_before = page.used.added.read();
        self.submit();
        if !poll(|| page.used.added.read() != used_before) {
            return Err(RequestError::TimedOut);
        }
        // What the disk wrote is only complete once it counted the request.
        fence(Ordering::Acquire);
        match page.outcome.read() {
            OUTCOME_OK => Ok(()),
            _ => Err(RequestError::Failed),
        }
    }

    /// The parts of a request, in the order that the standard requires.
    fn describe(&self, operation: Operation, size_bytes: usize) -> [Descriptor; REQUEST_PARTS] {
        let block_flags = match operation {
            Operation::Read => DESCRIPTOR_FOR_DEVICE,
            Operation::Write => 0,
        };
        let in_page = |offset: usize| self.state.page_start.offset(offset as u64);
        let header = in_page(offset_of!(SharedPage, header));
        let outcome = in_page(offset_of!(SharedPage, outcome));
        let parts = [
            (header, size_of::<Header>(), 0),
            (self.state.blocks_start, size_bytes, block_flags),
            (outcome, 1, DESCRIPTOR_FOR_DEVICE),
        ];
        array::from_fn(|position| {
            let (address, length, flags) = parts[position];
            let continues = if position + 1 < REQUEST_PARTS {
                DESCRIPTOR_CONTINUES
            } else {
                0
            };
            Descriptor {
                address: address.as_u64(),
                length: length as u32,
                flags: flags | continues,
                next: position as u16 + 1,
            }
        })
    }

    /// Pass the request that starts at the first descriptor to the disk.
    fn submit(&self) {
        let available = &self.state.page.available;
        let added = available.added.read();
        available.entries[usize::from(added) % QUEUE_SIZE].write(0);
        // The disk may look at the request as soon as it is counted.
        fence(Ordering::Release);
        available.added.write(added.wrapping_add(1));
        fence(Ordering::SeqCst);
        self.state.doorbell.ring();
    }
}

/// A disk that was set up when the kernel started.
struct Disk {
    block_count: u64,
    /// `None` once the disk stopped answering.
    driver: IrqSpinlock<Option<VirtioBlk<Ready>>>,
}

impl Disk {
    fn new(address: PciAddress) -> Result<Self, SetupError> {
        let driver = VirtioBlk::new(address)?.negotiate()?.start()?;
        Ok(Self {
            block_count: driver.block_count(),
            driver: IrqSpinlock::new(Some(driver)),
        })
    }

    fn with_driver(
        &self,
        request: impl FnOnce(&VirtioBlk<Ready>) -> Result<(), RequestError>,
    ) -> Result<(), Errno> {
        let mut slot = self.driver.lock();
        let driver = slot.as_ref().ok_or(Errno::Io)?;
        let Err(error) = request(driver) else {
            return Ok(());
        };
        if error == RequestError::TimedOut {
            let stopped = driver.transport.reset();
            println!("[disk] no answer, so it is not used any more: {stopped:?}");
            *slot = None;
        }
        Err(Errno::Io)
    }
}

impl BlockDevice for Disk {
    fn block_count(&self) -> u64 {
        self.block_count
    }

    fn read_blocks(&self, first: BlockIndex, blocks: &mut [Block]) -> Result<(), Errno> {
        requests_from(first)
            .zip(blocks.chunks_mut(REQUEST_BLOCKS))
            .try_for_each(|(first, blocks)| self.with_driver(|driver| driver.read(first, blocks)))
    }

    fn write_blocks(&self, first: BlockIndex, blocks: &[Block]) -> Result<(), Errno> {
        requests_from(first)
            .zip(blocks.chunks(REQUEST_BLOCKS))
            .try_for_each(|(first, blocks)| self.with_driver(|driver| driver.write(first, blocks)))
    }
}

/// The first block of each request, if all but the last are as large as possible.
fn requests_from(first: BlockIndex) -> impl Iterator<Item = BlockIndex> {
    (first.0..).step_by(REQUEST_BLOCKS).map(BlockIndex)
}

static DISK: Once<Disk> = Once::new();

/// Set up the first virtio disk among `devices`.
pub fn init(devices: &[PciAddress]) {
    let is_disk = |device: &&PciAddress| DISK_IDS.contains(&device.id());
    let Some(&address) = devices.iter().find(is_disk) else {
        println!("[disk] none found");
        return;
    };
    match Disk::new(address) {
        Ok(disk) => {
            println!("[disk] {address} has {} blocks", disk.block_count);
            let _ = DISK.set(disk);
        }
        Err(error) => println!("[disk] cannot use {address}: {error:?}"),
    }
}

/// The disk, if the machine has one that works.
pub fn disk() -> Option<&'static dyn BlockDevice> {
    DISK.get().map(|disk| disk as &dyn BlockDevice)
}
