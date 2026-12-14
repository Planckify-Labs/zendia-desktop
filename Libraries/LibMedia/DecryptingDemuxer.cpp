/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibMedia/DecryptingDemuxer.h>

namespace Media {

void DecryptingDemuxer::report_initialization_data(Track const& track)
{
    if (track.encryption_initialization_data().is_empty())
        return;
    {
        MutexLocker locker(m_mutex);
        if (m_reported_tracks.set(track.identifier()) != HashSetResult::InsertedNewEntry)
            return;
    }
    // https://w3c.github.io/encrypted-media/#initdata-encountered
    // NB: Every Protection System Specific Header box of the track, together, is its "cenc" initialization data.
    ByteBuffer initialization_data;
    for (auto const& box : track.encryption_initialization_data())
        initialization_data.append(box.bytes());
    m_keys->report_initialization_data("cenc"_string, move(initialization_data));
}

DecoderErrorOr<void> DecryptingDemuxer::create_context_for_track(Track const& track)
{
    report_initialization_data(track);
    return m_inner->create_context_for_track(track);
}

DecoderErrorOr<Vector<Track>> DecryptingDemuxer::get_tracks_for_type(TrackType type)
{
    auto tracks = TRY(m_inner->get_tracks_for_type(type));
    for (auto const& track : tracks)
        report_initialization_data(track);
    return tracks;
}

DecoderErrorOr<Optional<Track>> DecryptingDemuxer::get_preferred_track_for_type(TrackType type)
{
    auto track = TRY(m_inner->get_preferred_track_for_type(type));
    if (track.has_value())
        report_initialization_data(*track);
    return track;
}

void DecryptingDemuxer::set_blocking_reads_aborted_for_track(Track const& track)
{
    {
        MutexLocker locker(m_mutex);
        m_aborted_tracks.set(track.identifier());
    }
    m_keys->wake_waiters();
    m_inner->set_blocking_reads_aborted_for_track(track);
}

void DecryptingDemuxer::reset_blocking_reads_aborted_for_track(Track const& track)
{
    {
        MutexLocker locker(m_mutex);
        m_aborted_tracks.remove(track.identifier());
    }
    m_inner->reset_blocking_reads_aborted_for_track(track);
}

DecoderErrorOr<CodedFrame> DecryptingDemuxer::get_next_sample_for_track(Track const& track)
{
    auto frame = TRY(m_inner->get_next_sample_for_track(track));
    if (!frame.encryption().has_value())
        return frame;
    auto const& encryption = *frame.encryption();

    // https://w3c.github.io/encrypted-media/#wait-for-key
    bool reported_waiting = false;
    while (true) {
        {
            MutexLocker locker(m_mutex);
            if (m_aborted_tracks.contains(track.identifier()))
                return DecoderError::with_description(DecoderErrorCategory::Aborted, "Waiting for a decryption key was aborted"sv);
        }

        auto seen_generation = m_keys->key_generation();

        if (auto decryptor = m_keys->external_decryptor()) {
            auto result = decryptor->decrypt(encryption, frame.data(), frame.presentation_timestamp().to_microseconds());
            if (result.status == ContentDecryptor::Status::Success) {
                auto data = DECODER_TRY_ALLOC(FixedArray<u8>::create(ReadonlyBytes { result.data.bytes() }));
                Optional<FixedArray<u8>> configuration;
                if (auto existing = frame.new_codec_configuration(); existing.has_value())
                    configuration = DECODER_TRY_ALLOC(FixedArray<u8>::create(*existing));
                auto decrypted = frame.with_data(move(data), move(configuration));
                decrypted.set_encryption({});
                return decrypted;
            }
            if (result.status == ContentDecryptor::Status::Error)
                return DecoderError::with_description(DecoderErrorCategory::Corrupted, "The CDM could not decrypt the sample"sv);
            // Status::NoKey -> fall through and wait for keys to change.
        } else if (auto key = m_keys->key_for(encryption.key_id.span()); key.has_value()) {
            auto data = DECODER_TRY_ALLOC(FixedArray<u8>::create(frame.data()));
            if (auto result = decrypt_sample(data.span(), key->bytes(), encryption); result.is_error())
                return DecoderError::with_description(DecoderErrorCategory::Corrupted, "A sample could not be decrypted"sv);
            Optional<FixedArray<u8>> configuration;
            if (auto existing = frame.new_codec_configuration(); existing.has_value())
                configuration = DECODER_TRY_ALLOC(FixedArray<u8>::create(*existing));
            auto decrypted = frame.with_data(move(data), move(configuration));
            decrypted.set_encryption({});
            return decrypted;
        }

        if (!reported_waiting) {
            reported_waiting = true;
            m_keys->report_waiting_for_key();
        }
        (void)m_keys->wait_for_change(seen_generation, AK::Duration::from_milliseconds(250));
    }
}

}
