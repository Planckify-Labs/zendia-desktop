set(SOURCES
    CdmClient.cpp
    Client.cpp
    RemoteLiveSource.cpp
    RemoteMediaStream.cpp
    RemotePlaybackManager.cpp
    RemoteSourceBuffer.cpp
)

compile_ipc(../../Services/CdmServer/CdmClient.ipc ../../Services/CdmServer/CdmClientEndpoint.h)
compile_ipc(../../Services/CdmServer/CdmServer.ipc ../../Services/CdmServer/CdmServerEndpoint.h)
compile_ipc(../../Services/MediaServer/MediaClient.ipc ../../Services/MediaServer/MediaClientEndpoint.h)
compile_ipc(../../Services/MediaServer/MediaServer.ipc ../../Services/MediaServer/MediaServerEndpoint.h)

set(GENERATED_SOURCES
    ../../Services/CdmServer/CdmClientEndpoint.h
    ../../Services/CdmServer/CdmServerEndpoint.h
    ../../Services/MediaServer/MediaClientEndpoint.h
    ../../Services/MediaServer/MediaServerEndpoint.h
)

ladybird_lib(LibMediaClient mediaclient)
target_link_libraries(LibMediaClient PRIVATE LibCore LibGfx LibIPC LibMedia)
