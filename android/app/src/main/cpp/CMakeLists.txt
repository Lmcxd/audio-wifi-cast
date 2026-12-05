cmake_minimum_required(VERSION 3.22.1)
project(awc)

find_package(oboe REQUIRED CONFIG)

add_library(awc SHARED native-lib.cpp)
target_link_libraries(awc oboe::oboe log)
