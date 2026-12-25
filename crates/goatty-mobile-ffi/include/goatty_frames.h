// The calls made for every frame, which the bindings would copy too often.
// Written in Rust: core/crates/goatty-mobile-ffi/src/native.rs
#ifndef GOATTY_FRAMES_H
#define GOATTY_FRAMES_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/// The display list's layout, which the app has to know.
int32_t goatty_layout_version(void);

/// Writes a pane's frame into `buffer`. Returns its size, `-n` when it needs
/// `n` bytes, 0 when the pane is gone.
int32_t goatty_frame(uint64_t pane, uint8_t *_Nonnull buffer, size_t len, bool forget);

/// Copies an image of the last frame into `buffer` as RGBA, premultiplied.
bool goatty_image(uint64_t pane, uint64_t id, uint8_t *_Nonnull buffer, size_t len);

/// The lines and blocks of a character, see `shapes.rs`. Returns how many
/// numbers there are, and writes them if there's room.
size_t goatty_shape(uint32_t character, float width, float height, float font_size, float *_Nullable out, size_t capacity);

void goatty_start_log(bool verbose);

#endif
