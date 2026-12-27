# eithne kernel - top-level Makefile
#
# Targets:
#   make           - build the kernel, the user programs and the boot image
#   make run       - boot in QEMU with the console in this terminal
#   make run-gui   - boot in QEMU with a framebuffer window
#   make check     - check formatting, lints, host tests and the kernel's size
#   make test      - run the host tests
#   make boot-test - boot in QEMU, run the self-test and type into the shell
#   make clean     - remove all build output

CARGO        := cargo
CARGO_FLAGS  := --release
KERNEL_BUILD := --target x86_64-unknown-uefi $(CARGO_FLAGS) -p eithne

USER_BINS    := cat ls mkdir rm stat write
USER_BUILD   := --target x86_64-unknown-none $(CARGO_FLAGS) \
                $(addprefix -p ,shell selftest $(USER_BINS))

BUILD_DIR    := target
KERNEL_EFI   := $(BUILD_DIR)/x86_64-unknown-uefi/release/eithne.efi
# Lower this when the kernel shrinks. Raise it only for code worth the space.
KERNEL_MAX_BYTES := 139264
USER_BIN_DIR := $(BUILD_DIR)/x86_64-unknown-none/release

# Boot images: the same system with a different first program.
ESP_DIR          := $(BUILD_DIR)/esp
SELFTEST_ESP_DIR := $(BUILD_DIR)/esp-selftest

DISK_IMG     := $(BUILD_DIR)/disk.img
# QEMU locks a disk, so the tests would get in the way of `make run`.
TEST_DISK_IMG := $(BUILD_DIR)/test-disk.img
DISK_SIZE    := 64M

# The dev shell sets OVMF_X64.
OVMF         ?= $(or $(OVMF_X64),/usr/share/edk2/x64/OVMF.4m.fd)
# Ctrl-B, so that Ctrl-A reaches the guest.
QEMU_ESCAPE  := 0x02
QEMU         := qemu-system-x86_64 \
                -bios $(OVMF) \
                -drive format=raw,file=fat:rw:$(ESP_DIR) \
                -drive file=$(DISK_IMG),format=raw,if=none,id=disk0 \
                -device virtio-blk-pci,drive=disk0 \
                -net none \
                -echr $(QEMU_ESCAPE)

.PHONY: all kernel user esp run run-gui check fmt-check clippy test size-check \
        boot-test clean

all: esp

kernel:
	$(CARGO) build $(KERNEL_BUILD)

user:
	$(CARGO) build $(USER_BUILD)

# $(call assemble_esp,directory,first program)
define assemble_esp
	mkdir -p $(1)/EFI/BOOT $(1)/EFI/eithne/bin
	cp $(KERNEL_EFI) $(1)/EFI/BOOT/BOOTX64.EFI
	cp $(USER_BIN_DIR)/$(2) $(1)/EFI/eithne/init
	cp $(addprefix $(USER_BIN_DIR)/,$(USER_BINS)) $(1)/EFI/eithne/bin/
endef

esp: kernel user
	$(call assemble_esp,$(ESP_DIR),shell)
	$(call assemble_esp,$(SELFTEST_ESP_DIR),selftest)

$(DISK_IMG) $(TEST_DISK_IMG):
	mkdir -p $(BUILD_DIR)
	truncate -s $(DISK_SIZE) $@

run: esp $(DISK_IMG)
	@echo "==> Press Ctrl-B X to exit QEMU"
	$(QEMU) -nographic

run-gui: esp $(DISK_IMG)
	@echo "==> Press Ctrl-B X to exit QEMU"
	$(QEMU) -serial stdio -vga std

check: fmt-check clippy test size-check

fmt-check:
	$(CARGO) fmt --all --check

clippy:
	$(CARGO) clippy $(KERNEL_BUILD) -- -D warnings
	$(CARGO) clippy $(USER_BUILD) -- -D warnings
	$(CARGO) clippy --all-targets -- -D warnings
	$(CARGO) clippy -p boot-tests --all-targets -- -D warnings

test:
	$(CARGO) test

size-check: kernel
	@size=$$(wc -c < $(KERNEL_EFI)); \
	echo "kernel: $$size of $(KERNEL_MAX_BYTES) bytes"; \
	test $$size -le $(KERNEL_MAX_BYTES)

boot-test: esp $(TEST_DISK_IMG)
	OVMF_X64=$(OVMF) $(CARGO) test -p boot-tests

clean:
	$(CARGO) clean
