/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Atomic.h>
#include <AK/HashTable.h>
#include <LibMedia/CENC.h>
#include <LibMedia/Demuxer.h>
#include <LibMedia/Export.h>

namespace Media {

// Zendia: Passes a demuxer's frames on, decrypting the ones protected with Common Encryption with the keys of the
// media element's MediaKeys (Encrypted Media Extensions). A frame whose key isn't there waits for it; the element
// hears of that (waitingforkey), and of the tracks' initialization data (encrypted).
class MEDIA_API DecryptingDemuxer final : public Demuxer {
public:
    static NonnullRefPtr<DecryptingDemuxer> create(NonnullRefPtr<Demuxer> inner, NonnullRefPtr<ContentDecryptionKeys> keys)
    {
        return adopt_ref(*new DecryptingDemuxer(move(inner), move(keys)));
    }

    Demuxer& inner() { return *m_inner; }

    virtual DecoderErrorOr<void> create_context_for_track(Track const&) override;
    virtual DecoderErrorOr<Vector<Track>> get_tracks_for_type(TrackType) override;
    virtual DecoderErrorOr<Optional<Track>> get_preferred_track_for_type(TrackType) override;
    virtual DecoderErrorOr<CodedFrame> get_next_sample_for_track(Track const&) override;
    virtual String name() const override { return m_inner->name(); }
    virtual AK::Duration select_fast_seek_target_for_track(Track const& track, AK::Duration target, SeekMode mode) override { return m_inner->select_fast_seek_target_for_track(track, target, mode); }
    virtual DecoderErrorOr<DemuxerSeekResult> seek_to_most_recent_keyframe(Track const& track, AK::Duration timestamp, DemuxerSeekOptions options) override { return m_inner->seek_to_most_recent_keyframe(track, timestamp, options); }
    virtual DecoderErrorOr<AK::Duration> duration_of_track(Track const& track) override { return m_inner->duration_of_track(track); }
    virtual DecoderErrorOr<AK::Duration> total_duration() override { return m_inner->total_duration(); }
    virtual Optional<AK::UnixDateTime> start_time_realtime() const override { return m_inner->start_time_realtime(); }
    virtual AK::Duration earliest_possible_position() const override { return m_inner->earliest_possible_position(); }
    virtual DemuxerScanState const& scan_state() const override { return m_inner->scan_state(); }
    virtual void set_scan_state_change_handler(ScanStateChangeHandler handler) override { m_inner->set_scan_state_change_handler(move(handler)); }
    virtual void set_blocking_reads_aborted_for_track(Track const&) override;
    virtual void reset_blocking_reads_aborted_for_track(Track const&) override;
    virtual void set_read_blocked_change_handler_for_track(Track const& track, ReadBlockedChangeHandler handler) override { m_inner->set_read_blocked_change_handler_for_track(track, move(handler)); }

private:
    DecryptingDemuxer(NonnullRefPtr<Demuxer> inner, NonnullRefPtr<ContentDecryptionKeys> keys)
        : m_inner(move(inner))
        , m_keys(move(keys))
    {
    }

    void report_initialization_data(Track const&);

    NonnullRefPtr<Demuxer> m_inner;
    NonnullRefPtr<ContentDecryptionKeys> m_keys;
    Mutex m_mutex;
    HashTable<size_t> m_aborted_tracks;
    HashTable<size_t> m_reported_tracks;
};

}
