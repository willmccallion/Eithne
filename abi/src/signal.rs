//! Signal numbers.

numbered_enum! {
    /// A signal the kernel can deliver to a process.
    Signal: u8 {
        /// Ctrl+C was pressed.
        Interrupt = 2,
        /// The process ran an invalid instruction.
        IllegalInstruction = 4,
        /// An arithmetic error such as a division by zero.
        ArithmeticError = 8,
        /// End the process; it cannot be caught or ignored.
        Kill = 9,
        /// The process touched memory it may not access.
        SegmentationFault = 11,
        /// The process wrote to a pipe that has no reader.
        BrokenPipe = 13,
        /// A polite request to end the process.
        Terminate = 15,
        /// A child process ended.
        ChildExited = 17,
    }
}
