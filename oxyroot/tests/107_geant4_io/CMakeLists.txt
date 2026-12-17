cmake_minimum_required(VERSION 3.17)
project(oxyroot_geant4_io_tests LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(Geant4 REQUIRED)
include(${Geant4_USE_FILE})

foreach(target gen_col_wise gen_th1d gen_subdirs gen_row_wise)
    add_executable(${target} ${target}.cc)
    target_link_libraries(${target} PRIVATE ${Geant4_LIBRARIES})
endforeach()
