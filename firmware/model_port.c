/* Compile this adapter separately against each unmodified Forge graph.h. */
#include "graph.h"
#include <stdint.h>

#if BT_GRAPH_INPUT_BYTES != FEATURE_COUNT * 8
#error "The frozen graph input width does not match the wire feature group"
#endif

uint8_t MODEL_DECISION(const uint8_t *packed_i32, uint8_t *target) {
    uint8_t input[BT_GRAPH_INPUT_BYTES];
    bt_graph_result result;
    for (uint8_t feature = 0; feature < FEATURE_COUNT; ++feature) {
        const uint8_t *source = packed_i32 + 4 * feature;
        uint8_t *destination = input + 8 * feature;
        for (uint8_t byte = 0; byte < 4; ++byte)
            destination[byte] = source[byte];
        const uint8_t extension = (source[3] & 0x80u) ? 0xffu : 0u;
        for (uint8_t byte = 4; byte < 8; ++byte)
            destination[byte] = extension;
    }
    if (bt_graph_infer(input, sizeof input, &result) != 1 || result.target > 1)
        return 0;
    *target = result.target;
    return 1;
}
