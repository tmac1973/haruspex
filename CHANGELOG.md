# Changelog

## [0.4.0](https://github.com/tmac1973/haruspex/compare/v0.3.6...v0.4.0) (2027-01-02)


### ⚠ BREAKING CHANGES

* **server:** keep sign-in cookies safe beside apps on the same host ([#2217](https://github.com/tmac1973/haruspex/issues/2217))

### Features

* **code:** browse and download a session's files in a browser ([#2214](https://github.com/tmac1973/haruspex/issues/2214)) ([6e96238](https://github.com/tmac1973/haruspex/commit/6e96238781412b226095a7b739d9a8a683a829c9))
* **code:** make 3D models from pictures and rig them on llama-toolchest ([#2247](https://github.com/tmac1973/haruspex/issues/2247)) ([c745662](https://github.com/tmac1973/haruspex/commit/c745662df5937d41b2e243bca588ea6f6947f59a))
* **code:** show the agent's to-do list in Code sessions ([#2219](https://github.com/tmac1973/haruspex/issues/2219)) ([29f8b6a](https://github.com/tmac1973/haruspex/commit/29f8b6a13f7a431a84a3d49e969f63c981fc7328))
* **jobs:** let a models spec say how each model is made ([#2264](https://github.com/tmac1973/haruspex/issues/2264)) ([bf34514](https://github.com/tmac1973/haruspex/commit/bf345145e7d56bf6b9cbb8bcd526e16433ff08a6))
* **jobs:** let jobs reach the 3d servers ([#2262](https://github.com/tmac1973/haruspex/issues/2262)) ([746ea98](https://github.com/tmac1973/haruspex/commit/746ea988142db0083695d796bbadaf7638de654a))
* **jobs:** let the 3d models judge take a finished glb ([#2263](https://github.com/tmac1973/haruspex/issues/2263)) ([8984124](https://github.com/tmac1973/haruspex/commit/8984124d61d54458f977ba6e968d9877e26911cc))
* **jobs:** make models from pictures in the 3d models job ([#2265](https://github.com/tmac1973/haruspex/issues/2265)) ([2df57ab](https://github.com/tmac1973/haruspex/commit/2df57abd4aa5a281a397a05523208eace46646cc))
* **server:** let agents in the container use node and npm ([#2213](https://github.com/tmac1973/haruspex/issues/2213)) ([57ea72e](https://github.com/tmac1973/haruspex/commit/57ea72e63223e424be69f7922b09a5efdc33a0d9))
* **server:** run check_3d in the container on Playwright's Chromium ([#2240](https://github.com/tmac1973/haruspex/issues/2240)) ([73dad69](https://github.com/tmac1973/haruspex/commit/73dad69a56f150dd4f169c8e8d2984b657adf02e))
* **skills:** ship image-to-3d, from a picture to a rigged model ([#2251](https://github.com/tmac1973/haruspex/issues/2251)) ([81d99bc](https://github.com/tmac1973/haruspex/commit/81d99bc03c9637ac400d719cbfd4e448776c30a1))
* **skills:** ship tested water, fog and cloth code for 3D scenes ([#2222](https://github.com/tmac1973/haruspex/issues/2222)) ([8fb6df5](https://github.com/tmac1973/haruspex/commit/8fb6df570e17a478f0adb26690064f2b12834bba))


### Bug Fixes

* **agent:** don't stop a turn for failed web reads, and ship Chromium in the server image ([#2241](https://github.com/tmac1973/haruspex/issues/2241)) ([a6aad89](https://github.com/tmac1973/haruspex/commit/a6aad896f357906ad3a431a4bd04ef4b63a345f4))
* **code:** ask a Code turn to go on when its model only reasons ([#2221](https://github.com/tmac1973/haruspex/issues/2221)) ([d37589e](https://github.com/tmac1973/haruspex/commit/d37589e5081b8dc80b4e886ed13080b04a36f32b))
* **code:** let app_exec follow auto-approve until the app is published ([#2253](https://github.com/tmac1973/haruspex/issues/2253)) ([1072fe3](https://github.com/tmac1973/haruspex/commit/1072fe33b3926c52d99aaaf64e8b258dcef4cc93))
* **home:** open email links in the browser on Linux ([#2234](https://github.com/tmac1973/haruspex/issues/2234)) ([c64958f](https://github.com/tmac1973/haruspex/commit/c64958f055d609b12bcd77fe3c20e4769c894202))
* **jobs:** let a coding job run a dev server in the background ([#2215](https://github.com/tmac1973/haruspex/issues/2215)) ([4538ce1](https://github.com/tmac1973/haruspex/commit/4538ce15e9e43152f2662710f3af4150798e7339))
* **mcp:** let the test browser trust the accepted App Toolchest certificate ([#2257](https://github.com/tmac1973/haruspex/issues/2257)) ([7d82447](https://github.com/tmac1973/haruspex/commit/7d8244713544c3d7eff2b49a2086ba353ce2b5db))
* **preview:** run 3D pages at full speed on Linux ([#2216](https://github.com/tmac1973/haruspex/issues/2216)) ([2b80867](https://github.com/tmac1973/haruspex/commit/2b80867724d871029bd3c1b85da6e9c166b5e6f1))
* **server:** answer the page's desktop-only actions, and end orphaned shells ([#2268](https://github.com/tmac1973/haruspex/issues/2268)) ([121ef74](https://github.com/tmac1973/haruspex/commit/121ef748a002c275291840557b693c6c3dba5dab))
* **server:** keep sign-in cookies safe beside apps on the same host ([#2217](https://github.com/tmac1973/haruspex/issues/2217)) ([a4104cf](https://github.com/tmac1973/haruspex/commit/a4104cf94b7f5d6f25aad21e5fa56773270853c0))
* **server:** let Playwright MCP run in the container image ([#2237](https://github.com/tmac1973/haruspex/issues/2237)) ([cf5c224](https://github.com/tmac1973/haruspex/commit/cf5c2241fe6a500718445c05f6b0d97504051262))
* **server:** let the container open app previews on the same computer ([#2255](https://github.com/tmac1973/haruspex/issues/2255)) ([15aef88](https://github.com/tmac1973/haruspex/commit/15aef881780dfa1573bb08047df429da5cfcb232))
* **server:** open an admin's folder picker in their own folder ([#2212](https://github.com/tmac1973/haruspex/issues/2212)) ([3a29374](https://github.com/tmac1973/haruspex/commit/3a293742596f4dee55791e8996cfc21c189a1d52))
* **server:** open the folder picker in the work folder with no users ([#2235](https://github.com/tmac1973/haruspex/issues/2235)) ([ee6fcf3](https://github.com/tmac1973/haruspex/commit/ee6fcf3a1128ce89c5c534e99be93f02d645cb2b))
* **settings:** keep old settings out when another window opens ([#2260](https://github.com/tmac1973/haruspex/issues/2260)) ([cc69c0d](https://github.com/tmac1973/haruspex/commit/cc69c0d027160a46e0af0f8c0c1ac20bd0c6727c))
* **settings:** keep the main window and its pop-outs on the same settings ([#2245](https://github.com/tmac1973/haruspex/issues/2245)) ([4aee1e8](https://github.com/tmac1973/haruspex/commit/4aee1e8f19d36523b03414fe6c97dd8913b94897))
* **shell:** give the assistant its web search back ([#2271](https://github.com/tmac1973/haruspex/issues/2271)) ([d52a724](https://github.com/tmac1973/haruspex/commit/d52a7248a43b12d7a5587c929756a53353eb7603))
* **skills:** hold a turn to the repo its user agreed to ([#2242](https://github.com/tmac1973/haruspex/issues/2242)) ([c38c3d3](https://github.com/tmac1973/haruspex/commit/c38c3d31735cbc0b2b222d8035854d3d834bf70f))
* **skills:** hold lean Chat to its tools, and let the Shell save skills ([#2229](https://github.com/tmac1973/haruspex/issues/2229)) ([758b77f](https://github.com/tmac1973/haruspex/commit/758b77f00e4fae8d9fd089676e29bafb2e0cd28e))
* **skills:** make "When the model uses skills" work again ([#2224](https://github.com/tmac1973/haruspex/issues/2224)) ([19ef041](https://github.com/tmac1973/haruspex/commit/19ef041ebd880bd85df9bcd81906b67519316477))
* **skills:** make core follow the skill rules the guide describes ([#2226](https://github.com/tmac1973/haruspex/issues/2226)) ([d0893e3](https://github.com/tmac1973/haruspex/commit/d0893e3b096cfaa5153c83026a3dba4a565c8b52)), refs [#2223](https://github.com/tmac1973/haruspex/issues/2223)
* **tools:** require old_str and new_str in fs_edit_text's schema ([#2269](https://github.com/tmac1973/haruspex/issues/2269)) ([1ba238b](https://github.com/tmac1973/haruspex/commit/1ba238bce568f5769feeea5d5556ca516486d2fa)), refs [#2266](https://github.com/tmac1973/haruspex/issues/2266)
* **video:** start a render again when melt hangs before its first frame ([#2230](https://github.com/tmac1973/haruspex/issues/2230)) ([830b7b5](https://github.com/tmac1973/haruspex/commit/830b7b5c22b011b7851cbcf8fe4239f3adb53a27)), refs [#2228](https://github.com/tmac1973/haruspex/issues/2228)
* **web:** ask about a repo's instructions on a server, and mend its pages ([#2236](https://github.com/tmac1973/haruspex/issues/2236)) ([543839c](https://github.com/tmac1973/haruspex/commit/543839c7a1227b0d7c8c73679b76cc43d82eca4c))
* **web:** follow settings changed in the window or on another page ([#2243](https://github.com/tmac1973/haruspex/issues/2243)) ([b43c7e3](https://github.com/tmac1973/haruspex/commit/b43c7e3ed6c8aad9390de0311809ede6ef9e1bd9))
* **web:** name the browser that browser-assisted search uses ([#2244](https://github.com/tmac1973/haruspex/issues/2244)) ([33f6269](https://github.com/tmac1973/haruspex/commit/33f62697b298ce1938080ca7d5c756cf0489913e))
* **web:** review skills in a browser page, and end its shells with it ([#2233](https://github.com/tmac1973/haruspex/issues/2233)) ([a996ea2](https://github.com/tmac1973/haruspex/commit/a996ea22ab8298a5f09a1f965afbc26a4b83927b)), refs [#2232](https://github.com/tmac1973/haruspex/issues/2232)
* **web:** run skills and read AGENTS.md on a page of the desktop ([#2238](https://github.com/tmac1973/haruspex/issues/2238)) ([fcf2e97](https://github.com/tmac1973/haruspex/commit/fcf2e97aee3448550741a57a4858f831aca76424))
* **web:** show notebooks a chat makes, and keep unsent chat text ([#2231](https://github.com/tmac1973/haruspex/issues/2231)) ([386b7da](https://github.com/tmac1973/haruspex/commit/386b7da47c4803493fc214852c74f081567f7422))
* **web:** show the questions of a turn sent over Remote control in the window ([#2246](https://github.com/tmac1973/haruspex/issues/2246)) ([9455110](https://github.com/tmac1973/haruspex/commit/9455110b0b237147346ae6303f40883ff42ce8f6))


### Documentation

* **guide:** describe the bend test and animating a rigged .glb ([#2250](https://github.com/tmac1973/haruspex/issues/2250)) ([88a4e85](https://github.com/tmac1973/haruspex/commit/88a4e85c60583afbd73f5f9899b81abd7e9aeea0))
* **skills:** add Godot import tips to image-to-3d ([#2258](https://github.com/tmac1973/haruspex/issues/2258)) ([3d27d66](https://github.com/tmac1973/haruspex/commit/3d27d66d42403ea345104c9f5c2c0c202194683e))
* **skills:** take bone names from check_3d's report ([#2256](https://github.com/tmac1973/haruspex/issues/2256)) ([1a1ffe1](https://github.com/tmac1973/haruspex/commit/1a1ffe1fd89d7ee04fbf37e8a812f59ff05510b9))

## [0.3.6](https://github.com/tmac1973/haruspex/compare/v0.3.5...v0.3.6) (2026-12-30)


### Features

* **code:** connect to an App Toolchest with its own certificate ([#2198](https://github.com/tmac1973/haruspex/issues/2198)) ([207d673](https://github.com/tmac1973/haruspex/commit/207d673d2d34d8a25f34958c2b94ea06919bcc58))
* **code:** create and deploy a new project to App Toolchest ([#2194](https://github.com/tmac1973/haruspex/issues/2194)) ([1f6248e](https://github.com/tmac1973/haruspex/commit/1f6248e9f2b56ba945c44480b362168c3b8ada57))
* **code:** deploy an existing project to App Toolchest ([#2196](https://github.com/tmac1973/haruspex/issues/2196)) ([07e1518](https://github.com/tmac1973/haruspex/commit/07e15180dc16e9e28e5efd0ced3492ba565fedbb))
* **code:** keep deploy targets and git access for App Toolchest projects ([#2192](https://github.com/tmac1973/haruspex/issues/2192)) ([dc94e1b](https://github.com/tmac1973/haruspex/commit/dc94e1b08fae15df99dfe58bfe2d92f60747c615))
* **code:** let the agent use the preview freely and ask before publishing ([#2193](https://github.com/tmac1973/haruspex/issues/2193)) ([8a803f9](https://github.com/tmac1973/haruspex/commit/8a803f9ebc44f2eaeb7317dd1486dbf3b9c5a792))
* **code:** push a project to its App Toolchest app without a shell ([#2201](https://github.com/tmac1973/haruspex/issues/2201)) ([c086478](https://github.com/tmac1973/haruspex/commit/c086478ce24895bb5e376abce06b1ad61c5423a6))
* **code:** show the deploy target and publish from the session header ([#2195](https://github.com/tmac1973/haruspex/issues/2195)) ([eaeeadc](https://github.com/tmac1973/haruspex/commit/eaeeadc97914fd47effb1b5d38b7c48ed1d69219))
* **code:** start a session in a new project by name ([#2190](https://github.com/tmac1973/haruspex/issues/2190)) ([8c98af3](https://github.com/tmac1973/haruspex/commit/8c98af3a9f54ae74bb2134d444cbf62d898f5392))
* **mcp:** connect to an App Toolchest server from Settings ([#2191](https://github.com/tmac1973/haruspex/issues/2191)) ([d050692](https://github.com/tmac1973/haruspex/commit/d050692ba42c9b08a5ee7018d336db7d10383e19))
* **server:** let admins choose who may deploy to App Toolchest ([#2203](https://github.com/tmac1973/haruspex/issues/2203)) ([1d880eb](https://github.com/tmac1973/haruspex/commit/1d880eb94207fa49181a2601de8b8d45dcf67898))
* **server:** let permitted users' agents use App Toolchest for their own apps ([#2200](https://github.com/tmac1973/haruspex/issues/2200)) ([7a7697f](https://github.com/tmac1973/haruspex/commit/7a7697fa6af6dad0b8ddff5c24e4672c6c316d2a))
* **server:** record who owns each App Toolchest app and who may deploy ([#2199](https://github.com/tmac1973/haruspex/issues/2199)) ([efa0970](https://github.com/tmac1973/haruspex/commit/efa097064d3051152643c41595591587b82138a5))
* **site:** group the user guide's pages, with a contents page ([#2187](https://github.com/tmac1973/haruspex/issues/2187)) ([c512464](https://github.com/tmac1973/haruspex/commit/c5124640018d2812fcc455e5536b6acf00a83731))


### Bug Fixes

* **chat:** keep tool calls and the step limit prompt in view ([#2188](https://github.com/tmac1973/haruspex/issues/2188)) ([6506f32](https://github.com/tmac1973/haruspex/commit/6506f326fc9bbe2baa4ff15351dacbfb211554ad))
* **code:** close two gaps in App Toolchest pushes, and test them on Windows and macOS ([#2210](https://github.com/tmac1973/haruspex/issues/2210)) ([c5cab0e](https://github.com/tmac1973/haruspex/commit/c5cab0ea0b3b94e0bc6c4679deb67b0c119920f6))
* **code:** name what a push reaches, and allow projects in the home folder ([#2207](https://github.com/tmac1973/haruspex/issues/2207)) ([5f4ce7a](https://github.com/tmac1973/haruspex/commit/5f4ce7acaeff18cf36c45b82794361af4dccc30c))
* **server:** let the sandbox work in a container where SELinux is enforced ([#2205](https://github.com/tmac1973/haruspex/issues/2205)) ([cab3e60](https://github.com/tmac1973/haruspex/commit/cab3e60db49882a185a4821e72ea040a24bd363d))
* **server:** refuse to build an image whose sidecars can't start ([#2206](https://github.com/tmac1973/haruspex/issues/2206)) ([04e0c30](https://github.com/tmac1973/haruspex/commit/04e0c304bb370c53fa9fa2c8286a6152e78594ed))


### Documentation

* plan App Toolchest for server users ([#2197](https://github.com/tmac1973/haruspex/issues/2197)) ([f479c13](https://github.com/tmac1973/haruspex/commit/f479c1379a223974c7ced96ed2dc1eba7561853c))
* plan new projects and App Toolchest deploys ([#2189](https://github.com/tmac1973/haruspex/issues/2189)) ([9b60455](https://github.com/tmac1973/haruspex/commit/9b6045598924597bc7132b7179cbea49d2b85b6a))
* set up App Toolchest for the people on a server ([#2204](https://github.com/tmac1973/haruspex/issues/2204)) ([2584bcc](https://github.com/tmac1973/haruspex/commit/2584bcc11cf21f9ec5eb0f506df0a546d2ced73a))

## [0.3.5](https://github.com/tmac1973/haruspex/compare/v0.3.4...v0.3.5) (2026-12-27)


### Features

* **core:** let a turn ask for a reply written to be read aloud ([#2140](https://github.com/tmac1973/haruspex/issues/2140)) ([99adc59](https://github.com/tmac1973/haruspex/commit/99adc59a8684fa27adb7172468fc2176eb762fdb))
* **mcp:** answer an MCP server's questions in the shape it asks for ([#2161](https://github.com/tmac1973/haruspex/issues/2161)) ([b1ac971](https://github.com/tmac1973/haruspex/commit/b1ac971af07d38d19751b60b70dbb5986fe9d7fb)), refs [#2158](https://github.com/tmac1973/haruspex/issues/2158)
* **notebooks:** add the mic button to the notebook chat ([#2146](https://github.com/tmac1973/haruspex/issues/2146)) ([6f618c9](https://github.com/tmac1973/haruspex/commit/6f618c901e0752af3589c5c0cb61241ce92cfbb9)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **server:** carry spoken conversations over the web API ([#2168](https://github.com/tmac1973/haruspex/issues/2168)) ([ab3cd77](https://github.com/tmac1973/haruspex/commit/ab3cd773b18db6d47b4bca21f070e9d4123fda46)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **voice:** add a detector for the end of a spoken turn ([#2132](https://github.com/tmac1973/haruspex/issues/2132)) ([6a49d1a](https://github.com/tmac1973/haruspex/commit/6a49d1aed9f5cb3fb80cf0d16d0d82269fd6153b)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **voice:** add an echo canceller and a room check for it ([#2130](https://github.com/tmac1973/haruspex/issues/2130)) ([095ebdf](https://github.com/tmac1973/haruspex/commit/095ebdf7e72db6b1761416ec7df1e3d9dd2b9472)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **voice:** add spoken conversation to chat, behind a preview setting ([#2145](https://github.com/tmac1973/haruspex/issues/2145)) ([6a2b127](https://github.com/tmac1973/haruspex/commit/6a2b1275d424b9a1221b8321f241f8f4f2eeeb11)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **voice:** add spoken conversation to shell, code and notebooks ([#2151](https://github.com/tmac1973/haruspex/issues/2151)) ([b85cac6](https://github.com/tmac1973/haruspex/commit/b85cac6ec07211b09884252bbb51efd5627a9880))
* **voice:** add the conversation engine ([#2134](https://github.com/tmac1973/haruspex/issues/2134)) ([c6c5bfd](https://github.com/tmac1973/haruspex/commit/c6c5bfd4f73125e5d8867e9862d710674e6392c7)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **voice:** answer questions and approvals by voice ([#2157](https://github.com/tmac1973/haruspex/issues/2157)) ([e113116](https://github.com/tmac1973/haruspex/commit/e113116dba7383c8e58d9d71c278e739e19edab6)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **voice:** hear with Cohere's Nano, and keep whisper for video and other languages ([#2135](https://github.com/tmac1973/haruspex/issues/2135)) ([df6322a](https://github.com/tmac1973/haruspex/commit/df6322a6002127fc251c515d53582da4145ee114)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **voice:** run conversations on the desktop's microphone and speakers ([#2137](https://github.com/tmac1973/haruspex/issues/2137)) ([0ca987d](https://github.com/tmac1973/haruspex/commit/0ca987d2a8d3896a2a3637a667db7bf3f41cb1e1)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **voice:** say when the microphone sends no sound ([#2171](https://github.com/tmac1973/haruspex/issues/2171)) ([224ad67](https://github.com/tmac1973/haruspex/commit/224ad67f4cb9551ea178f2383c57152d0fa3afe2)), refs [#2141](https://github.com/tmac1973/haruspex/issues/2141)
* **voice:** speak conversations with Pocket TTS, in your own voice if you like ([#2162](https://github.com/tmac1973/haruspex/issues/2162)) ([5e233cc](https://github.com/tmac1973/haruspex/commit/5e233cc2e8df2417232d81c8e7bc82fc022fe022))
* **voice:** spoken conversation in every composer ([#2167](https://github.com/tmac1973/haruspex/issues/2167)) ([7b353ad](https://github.com/tmac1973/haruspex/commit/7b353ad870a68b408a0a0358337c70ce435a128b))
* **voice:** spoken stop, hold on and progress updates ([#2156](https://github.com/tmac1973/haruspex/issues/2156)) ([1547ee1](https://github.com/tmac1973/haruspex/commit/1547ee1f9a532b914ad6b402e2c355c7c1496a01)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **voice:** turn a streaming answer into sentences to speak ([#2143](https://github.com/tmac1973/haruspex/issues/2143)) ([9d328cd](https://github.com/tmac1973/haruspex/commit/9d328cda4238eccc3233e78d2b00aeba37d7b654)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **web:** show a running code turn live on both sides ([#2174](https://github.com/tmac1973/haruspex/issues/2174)) ([58cf047](https://github.com/tmac1973/haruspex/commit/58cf047fd58be8609bca6c390fd87d04ce3ee857)), refs [#2121](https://github.com/tmac1973/haruspex/issues/2121)
* **web:** spoken conversation in the browser ([#2170](https://github.com/tmac1973/haruspex/issues/2170)) ([c6146ea](https://github.com/tmac1973/haruspex/commit/c6146ea17e0ca6b050dc83eac31a3968bb39fbc9)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)


### Bug Fixes

* **backup:** unlock the data folder when its lock is dropped ([#2133](https://github.com/tmac1973/haruspex/issues/2133)) ([eea9d97](https://github.com/tmac1973/haruspex/commit/eea9d971b31ec4568e88841f1543671561b2574e))
* **chat:** keep what you said while a turn ran ([#2148](https://github.com/tmac1973/haruspex/issues/2148)) ([f08ef55](https://github.com/tmac1973/haruspex/commit/f08ef55428c22053cf93124035bf06c0b03338a1)), refs [#2147](https://github.com/tmac1973/haruspex/issues/2147)
* **code:** name a session when the model thinks first ([#2153](https://github.com/tmac1973/haruspex/issues/2153)) ([95e8fb8](https://github.com/tmac1973/haruspex/commit/95e8fb8dbb94a6d70b168bba5fdad44c879ee465))
* **dev:** fetch every missing sidecar in make dev and make app ([#2169](https://github.com/tmac1973/haruspex/issues/2169)) ([fab6b63](https://github.com/tmac1973/haruspex/commit/fab6b63cd3ed86e5839049f9167fed1326bb93a2))
* **inference:** make "thinking off" reach every model that can obey it ([#2155](https://github.com/tmac1973/haruspex/issues/2155)) ([2832b48](https://github.com/tmac1973/haruspex/commit/2832b48899a01c3ed77be299cf93bde0f68978a8)), refs [#2152](https://github.com/tmac1973/haruspex/issues/2152)
* keep Settings usable when one section breaks ([#2144](https://github.com/tmac1973/haruspex/issues/2144)) ([c4235a7](https://github.com/tmac1973/haruspex/commit/c4235a781db48dc1c03997252d8f66abaa198183))
* **mcp:** show an MCP server's question to the user ([#2159](https://github.com/tmac1973/haruspex/issues/2159)) ([c7f723c](https://github.com/tmac1973/haruspex/commit/c7f723ca5146adc251ba704cbc7984a589d35d2d))
* **notebooks:** refuse a paired computer's message when the agent is busy ([#2150](https://github.com/tmac1973/haruspex/issues/2150)) ([9e83bbe](https://github.com/tmac1973/haruspex/commit/9e83bbec5754d5a294d05d7a9455c3889901c739)), refs [#2149](https://github.com/tmac1973/haruspex/issues/2149)
* open Settings in lean mode with two MCP servers of the same name ([#2126](https://github.com/tmac1973/haruspex/issues/2126)) ([f759450](https://github.com/tmac1973/haruspex/commit/f7594504dc1f86deaf320de460c2ad3afb8df8e7))
* **shell:** show the assistant's log in order, and keep tool results between turns ([#2128](https://github.com/tmac1973/haruspex/issues/2128)) ([8e7eb61](https://github.com/tmac1973/haruspex/commit/8e7eb61d3c659091792452a6375ad35e04b34c3f))
* **ui:** keep messages off the composer's buttons ([#2172](https://github.com/tmac1973/haruspex/issues/2172)) ([19c6621](https://github.com/tmac1973/haruspex/commit/19c6621659c32818f385017c8ad2aa415e407f16))
* **voice:** end constant listening when the microphone is lost ([#2139](https://github.com/tmac1973/haruspex/issues/2139)) ([b814d51](https://github.com/tmac1973/haruspex/commit/b814d51933ddc518ef2c5e1300fd2b98882014d5)), refs [#2138](https://github.com/tmac1973/haruspex/issues/2138)
* **voice:** ignore coughs, skip titles and sources, and hear faster on a busy computer ([#2163](https://github.com/tmac1973/haruspex/issues/2163)) ([fc49e83](https://github.com/tmac1973/haruspex/commit/fc49e83c5b6c738a175361056b0d70d97cfa4d86))
* **voice:** keep Haruspex's own voice out and the first word in ([#2164](https://github.com/tmac1973/haruspex/issues/2164)) ([49c12e1](https://github.com/tmac1973/haruspex/commit/49c12e1fd540549437ca4ffe13826e2b68fc63b7))
* **voice:** let a quick "no" stop an approval, and say where an email goes ([#2160](https://github.com/tmac1973/haruspex/issues/2160)) ([ae714f3](https://github.com/tmac1973/haruspex/commit/ae714f39d9557b353f4e63f77caa8da14c8d8cf4)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **voice:** notice an echo that starts during a reply ([#2165](https://github.com/tmac1973/haruspex/issues/2165)) ([0153aef](https://github.com/tmac1973/haruspex/commit/0153aef13302ae5ddc35787e80b4276c1da403b4))
* **voice:** show a conversation only on its own chat's mic ([#2154](https://github.com/tmac1973/haruspex/issues/2154)) ([c97405a](https://github.com/tmac1973/haruspex/commit/c97405a6ca7038161c8a9943a4489d741e85d01a)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **voice:** spin the mic button's ring while a phrase is transcribed ([#2142](https://github.com/tmac1973/haruspex/issues/2142)) ([8f86401](https://github.com/tmac1973/haruspex/commit/8f86401b774b67f63cc201f077a3af0588cc9cfa))
* **voice:** stop sending words nobody said ([#2166](https://github.com/tmac1973/haruspex/issues/2166)) ([d4e7a85](https://github.com/tmac1973/haruspex/commit/d4e7a859d8636aa2f0717ed7904672543810cbca))
* **web:** keep the message box on the screen on a phone ([#2177](https://github.com/tmac1973/haruspex/issues/2177)) ([af8088d](https://github.com/tmac1973/haruspex/commit/af8088df1525d08a81909d7be5909383db0a63ac)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **web:** leave the step limit to the page that shows the turn ([#2182](https://github.com/tmac1973/haruspex/issues/2182)) ([ddb8f6f](https://github.com/tmac1973/haruspex/commit/ddb8f6fa9d9f6b9ece77f96d2b808cd28e810ae7)), refs [#2175](https://github.com/tmac1973/haruspex/issues/2175)
* **web:** make notebooks, jobs and the shell's assistant fit a phone ([#2178](https://github.com/tmac1973/haruspex/issues/2178)) ([0ae89e5](https://github.com/tmac1973/haruspex/commit/0ae89e5d23a59dbde425def32063691f7214ae6b))
* **web:** report watched commands, open files and stop refused calls in the browser ([#2173](https://github.com/tmac1973/haruspex/issues/2173)) ([4c6dd97](https://github.com/tmac1973/haruspex/commit/4c6dd976f9a09eb47dd746ee46ec53854cdfd6b2))
* **web:** show running chats after a reload, and small web client faults ([#2183](https://github.com/tmac1973/haruspex/issues/2183)) ([80c2e6c](https://github.com/tmac1973/haruspex/commit/80c2e6cddcd5e63a438c5a5251249a700611e5aa)), refs [#2181](https://github.com/tmac1973/haruspex/issues/2181)
* **web:** sign-in, voice volume, pictures and button size on a phone ([#2179](https://github.com/tmac1973/haruspex/issues/2179)) ([7c17377](https://github.com/tmac1973/haruspex/commit/7c1737704dd617d85ad115ed6bbe06084b9cc106))


### Documentation

* **plan:** plan hands-free voice conversation ([#2129](https://github.com/tmac1973/haruspex/issues/2129)) ([ea8898d](https://github.com/tmac1973/haruspex/commit/ea8898dbdcf069d3f8ae4149f75199010541136c)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)
* **plan:** tell Haruspex's own voice by sound, not by words ([#2131](https://github.com/tmac1973/haruspex/issues/2131)) ([53db70c](https://github.com/tmac1973/haruspex/commit/53db70c7d7121d2829bef6b3795c5d77b23b9370)), refs [#1119](https://github.com/tmac1973/haruspex/issues/1119)

## [0.3.4](https://github.com/tmac1973/haruspex/compare/v0.3.3...v0.3.4) (2026-12-23)


### Features

* **code:** make sprites and preview pages from a browser ([#2074](https://github.com/tmac1973/haruspex/issues/2074)) ([b8bbf88](https://github.com/tmac1973/haruspex/commit/b8bbf882f543348fa1bbcb56cf43439346fae12c)), refs [#2073](https://github.com/tmac1973/haruspex/issues/2073)
* **code:** switch textures and sprites off per session in Extras ([#2061](https://github.com/tmac1973/haruspex/issues/2061)) ([d9af20f](https://github.com/tmac1973/haruspex/commit/d9af20f0ebbcf15c48039857c5ee5f15930e1748))
* **textures:** an expression layer over inputs that always tile ([#2069](https://github.com/tmac1973/haruspex/issues/2069)) ([ff033a8](https://github.com/tmac1973/haruspex/commit/ff033a886de69a252745d8967f7716a3fec75126))
* **textures:** mix layers, natural ground, and a check for spots that repeat ([#2067](https://github.com/tmac1973/haruspex/issues/2067)) ([5ce0bd8](https://github.com/tmac1973/haruspex/commit/5ce0bd8836049adf1dbce606465c3cb6b61a8423))
* **textures:** presets, small edits, and the recipe guide on request ([#2064](https://github.com/tmac1973/haruspex/issues/2064)) ([26adde5](https://github.com/tmac1973/haruspex/commit/26adde52109f677c9c0e7d75426fe08f957d4a00))
* **textures:** smooth materials with PBR maps for 3D models ([#2070](https://github.com/tmac1973/haruspex/issues/2070)) ([66304d4](https://github.com/tmac1973/haruspex/commit/66304d49674d0e1a328895a58fa84bd981e5632e))


### Bug Fixes

* **agent:** follow the response token settings and stop claiming a spent tool budget ([#2066](https://github.com/tmac1973/haruspex/issues/2066)) ([55561dd](https://github.com/tmac1973/haruspex/commit/55561ddbbb7712c70848308478b085786a5805df))
* **agent:** keep your request, summarise long chats and finish cut answers ([#2109](https://github.com/tmac1973/haruspex/issues/2109)) ([80d7efd](https://github.com/tmac1973/haruspex/commit/80d7efda723d952697b7813711e7a8c4625b12ad))
* **backup:** keep folders a failed restore had not moved ([#2090](https://github.com/tmac1973/haruspex/issues/2090)) ([649cf1d](https://github.com/tmac1973/haruspex/commit/649cf1d48306d97f104a9584f69814752b1a1167))
* **backup:** make backups whole, private and safe to restore ([#2105](https://github.com/tmac1973/haruspex/issues/2105)) ([9d10fde](https://github.com/tmac1973/haruspex/commit/9d10fde2217cb26544c421399d47c85f447ddfa1))
* **chat:** keep audio off another computer's chat, and cancel only the caller's memory passes ([#2117](https://github.com/tmac1973/haruspex/issues/2117)) ([ca282e7](https://github.com/tmac1973/haruspex/commit/ca282e71cdf78f7e66fe3682a4d38688c56094c8))
* **chat:** keep history, stopped answers and prompts when turns run in core ([#2098](https://github.com/tmac1973/haruspex/issues/2098)) ([7274dee](https://github.com/tmac1973/haruspex/commit/7274dee547a08a5ac5a9e9154ab18b4aff90c9ee))
* **chat:** tell the assistant an answer was stopped, and refuse audio it can't send ([#2111](https://github.com/tmac1973/haruspex/issues/2111)) ([3277ac4](https://github.com/tmac1973/haruspex/commit/3277ac42ce4242cc6f447605eee6a47fe1419163))
* **code:** count every pull request check, and let Auto-fix retry ([#2099](https://github.com/tmac1973/haruspex/issues/2099)) ([bbbbd24](https://github.com/tmac1973/haruspex/commit/bbbbd24ea7382a4ef16f1e303187c5326fec0733))
* **code:** grey out sprites in a browser, and close Extras on Escape ([#2072](https://github.com/tmac1973/haruspex/issues/2072)) ([f314b65](https://github.com/tmac1973/haruspex/commit/f314b65aabc15d17e4e5f93fed77bc1cd7bd7bf3))
* **code:** keep work in a kept worktree, and count auto-fix turns that push nothing ([#2115](https://github.com/tmac1973/haruspex/issues/2115)) ([b9bd12d](https://github.com/tmac1973/haruspex/commit/b9bd12d43c6df24622ceefad852913f5f4438913)), refs [#2100](https://github.com/tmac1973/haruspex/issues/2100)
* **code:** keep your own commits, edits and files when Haruspex uses git ([#2093](https://github.com/tmac1973/haruspex/issues/2093)) ([5a8d544](https://github.com/tmac1973/haruspex/commit/5a8d544e07ac912b719fac1201634df5b3c8e93f))
* **code:** show what Claude calls cost in a session's meter ([#2063](https://github.com/tmac1973/haruspex/issues/2063)) ([be58e16](https://github.com/tmac1973/haruspex/commit/be58e16fd6e4afcdb8a631e7cf5a9bd74abbcc49))
* **dav:** show running, all-day and unreadable calendar entries ([#2097](https://github.com/tmac1973/haruspex/issues/2097)) ([5ca7d04](https://github.com/tmac1973/haruspex/commit/5ca7d042ddfc5401db0cecf7ac6bcc0ea31af8a1))
* **db:** keep memories, chat search and pictures right, and empty Trash on the server ([#2108](https://github.com/tmac1973/haruspex/issues/2108)) ([5aa75a3](https://github.com/tmac1973/haruspex/commit/5aa75a3970996f471d59b45ae2b8577f0976dd8d))
* **email:** keep all of a message when reading, listing, searching and sending ([#2096](https://github.com/tmac1973/haruspex/issues/2096)) ([64e0824](https://github.com/tmac1973/haruspex/commit/64e08244bbd9b10b7b690c62e1e4dff0b51be9c1))
* follow other computers' sessions again, and test the whole workspace on macOS and Windows ([#2119](https://github.com/tmac1973/haruspex/issues/2119)) ([cb90635](https://github.com/tmac1973/haruspex/commit/cb90635873e4e744db724124ab781918909a673e))
* **inference:** give Claude 5.6 models the refusal fallback and medium effort ([#2065](https://github.com/tmac1973/haruspex/issues/2065)) ([bdff34d](https://github.com/tmac1973/haruspex/commit/bdff34d96340fd003f3801016eb6446c01f48932))
* **inference:** send a saved server's key with a session's own model ([#2060](https://github.com/tmac1973/haruspex/issues/2060)) ([ef0f813](https://github.com/tmac1973/haruspex/commit/ef0f8135f75d189877084292beb692022398d3ed))
* **jobs:** keep runs from hanging, and queue them by the guide's rules ([#2092](https://github.com/tmac1973/haruspex/issues/2092)) ([7a18105](https://github.com/tmac1973/haruspex/commit/7a1810542a5e1e7f5decebe783c6b82690e22797))
* **jobs:** keep the materials a 3D models request names ([#2071](https://github.com/tmac1973/haruspex/issues/2071)) ([f9969d8](https://github.com/tmac1973/haruspex/commit/f9969d81482b1bd936dc744ac628e42903343db4))
* **memory:** save nothing more once memory is off ([#2113](https://github.com/tmac1973/haruspex/issues/2113)) ([f9f89d7](https://github.com/tmac1973/haruspex/commit/f9f89d758a0a523c0e19af8689ce34a2cc218795))
* **models:** keep a model picked from the models folder, and let stuck downloads finish or stop ([#2091](https://github.com/tmac1973/haruspex/issues/2091)) ([bbe03d6](https://github.com/tmac1973/haruspex/commit/bbe03d6d5e61523fab3c198b777a7e3d2ab698c3))
* **notebooks:** keep every value when importing and exporting ([#2101](https://github.com/tmac1973/haruspex/issues/2101)) ([b0923da](https://github.com/tmac1973/haruspex/commit/b0923da6759bde900af4bc07f27d5f55a00a2de6))
* **notebooks:** keep typing and agent changes when both edit a card ([#2103](https://github.com/tmac1973/haruspex/issues/2103)) ([0476b37](https://github.com/tmac1973/haruspex/commit/0476b374df748edcd5ca7eaffac5704c0734675c))
* **remote:** keep every turn, song and setting a browser touches ([#2104](https://github.com/tmac1973/haruspex/issues/2104)) ([38b0054](https://github.com/tmac1973/haruspex/commit/38b00540f5a5379b90ac79d58ed852097a9ce0fe))
* **server:** end access from other computers when it is turned off ([#2114](https://github.com/tmac1973/haruspex/issues/2114)) ([d95a5c4](https://github.com/tmac1973/haruspex/commit/d95a5c4f707a36c7a2c069235e93c88a3ef96b5a))
* **server:** end access when it is taken away, and keep it until then ([#2095](https://github.com/tmac1973/haruspex/issues/2095)) ([7105e62](https://github.com/tmac1973/haruspex/commit/7105e629d9802458ee1aa7fe7099f454335874ad))
* **server:** take an imported user away again when their secrets can't be saved ([#2116](https://github.com/tmac1973/haruspex/issues/2116)) ([f6523ee](https://github.com/tmac1973/haruspex/commit/f6523ee61ff9292a0e28e698e5c2bdb0d01fdc89)), refs [#2106](https://github.com/tmac1973/haruspex/issues/2106)
* test video holds with the bundled ffmpeg, and pack real sidecars from a worktree ([#2122](https://github.com/tmac1973/haruspex/issues/2122)) ([8560660](https://github.com/tmac1973/haruspex/commit/85606601fb4d9510291ca44656e6f971cc1bb24f))
* **tools:** ask before python runs and before chat replaces a file ([#2107](https://github.com/tmac1973/haruspex/issues/2107)) ([9279cbc](https://github.com/tmac1973/haruspex/commit/9279cbca3453f76da72d3e7acc56cb5bfed20b31))
* **tools:** make allow once cover one python run and refuse a blind second rewrite ([#2112](https://github.com/tmac1973/haruspex/issues/2112)) ([953e31f](https://github.com/tmac1973/haruspex/commit/953e31f89c8d8380d2fb7bc8428e2b72f35e82cf)), refs [#2078](https://github.com/tmac1973/haruspex/issues/2078)
* **video:** mute the right part of a sped-up clip, and exact holds and captions ([#2102](https://github.com/tmac1973/haruspex/issues/2102)) ([a6f6b86](https://github.com/tmac1973/haruspex/commit/a6f6b86f310d540d0771704362209c71e1f27908))

## [0.3.3](https://github.com/tmac1973/haruspex/compare/v0.3.2...v0.3.3) (2026-12-22)


### Features

* **backup:** back up now and restore from a Back up job's folder in Settings ([#2006](https://github.com/tmac1973/haruspex/issues/2006)) ([7dbc408](https://github.com/tmac1973/haruspex/commit/7dbc4082e45be59d034af09686a2b256a67cf723))
* **backup:** cancel a Drive sign-in that is waiting for the browser ([#2029](https://github.com/tmac1973/haruspex/issues/2029)) ([0c3cbf4](https://github.com/tmac1973/haruspex/commit/0c3cbf4884d032ab26230f7e97d884b3454fd656))
* **backup:** encrypt the whole backup with the job's passphrase ([#2022](https://github.com/tmac1973/haruspex/issues/2022)) ([8ac8777](https://github.com/tmac1973/haruspex/commit/8ac877726a94c2bfae5f9a52612a3ec57e9adb75))
* **backup:** let an admin's Back up job back up the whole server ([#2020](https://github.com/tmac1973/haruspex/issues/2020)) ([30ac82a](https://github.com/tmac1973/haruspex/commit/30ac82a345a311ea0bad2560173d851fd8caaf15))
* **backup:** list and restore an SFTP job's backups from Settings ([#2012](https://github.com/tmac1973/haruspex/issues/2012)) ([f2832a5](https://github.com/tmac1973/haruspex/commit/f2832a599e02c7c273637e72275ee740dedc2c89))
* **backup:** restore a whole backup from settings → general ([#1991](https://github.com/tmac1973/haruspex/issues/1991)) ([707f7e7](https://github.com/tmac1973/haruspex/commit/707f7e7c7661b3bb67f4d85bf016ef013baac92c))
* **backup:** seal saved secrets into scheduled backups with a passphrase ([#1995](https://github.com/tmac1973/haruspex/issues/1995)) ([f148b6c](https://github.com/tmac1973/haruspex/commit/f148b6c33faf9ee8d8a06383a76a5f4c8ead5e6b))
* **backup:** send Back up job backups to a Google Drive folder ([#2017](https://github.com/tmac1973/haruspex/issues/2017)) ([a4cfe3d](https://github.com/tmac1973/haruspex/commit/a4cfe3d2cbb469d77f1d08c2540462ebb7ae32b0))
* **backup:** send Back up job backups to an S3-compatible bucket ([#2016](https://github.com/tmac1973/haruspex/issues/2016)) ([cf6359c](https://github.com/tmac1973/haruspex/commit/cf6359c0d7a30dcbb1829f091c0abbd6938edfe3))
* **backup:** send Back up job backups to an SFTP server ([#2011](https://github.com/tmac1973/haruspex/issues/2011)) ([09967de](https://github.com/tmac1973/haruspex/commit/09967de074bd3ffa5e4468faebc83d2bb27ec66d))
* **backup:** stop a backup that has started when its run is cancelled ([#1999](https://github.com/tmac1973/haruspex/issues/1999)) ([dc020ed](https://github.com/tmac1973/haruspex/commit/dc020eda6f85bd840fd214aa894877b46788bd98))
* **code:** let a session's file tools reach outside its folder ([#2009](https://github.com/tmac1973/haruspex/issues/2009)) ([ae79323](https://github.com/tmac1973/haruspex/commit/ae793236b4e3fbea6a529a7ffe06be0005845cc4))
* **inference:** add the Anthropic API as a remote backend ([#1993](https://github.com/tmac1973/haruspex/issues/1993)) ([d3c3185](https://github.com/tmac1973/haruspex/commit/d3c3185c8ae0698731d8967c1b676d7105e1a951))
* **inference:** give each openrouter model its own reasoning choice ([#1998](https://github.com/tmac1973/haruspex/issues/1998)) ([d995989](https://github.com/tmac1973/haruspex/commit/d995989f87df5be2f2b089bef77e7e8cfc31b2b8))
* **inference:** let each model keep its own reasoning mode and effort ([#1996](https://github.com/tmac1973/haruspex/issues/1996)) ([16dee4d](https://github.com/tmac1973/haruspex/commit/16dee4d8e1cc5cb327ae6ee3a88ca74493adc8be))
* **inference:** speak the Anthropic Messages API behind the inference client ([#1992](https://github.com/tmac1973/haruspex/issues/1992)) ([35cfdc5](https://github.com/tmac1973/haruspex/commit/35cfdc594a4bf7a5aaf2cba79e1da8fd3c245288))
* **jobs:** add a backup job that saves Haruspex to a folder ([#1989](https://github.com/tmac1973/haruspex/issues/1989)) ([bbdd1f4](https://github.com/tmac1973/haruspex/commit/bbdd1f4f58b4185e12fb8425ece7052de6b75dba)), refs [#1988](https://github.com/tmac1973/haruspex/issues/1988)
* **jobs:** hide Backup folder for a Back up job that saves to SFTP, S3 or Drive ([#2025](https://github.com/tmac1973/haruspex/issues/2025)) ([5840648](https://github.com/tmac1973/haruspex/commit/584064865cc781288503e0d6bf80756c2b5e8b4e))
* **preview:** let the agent read the page and click, type and scroll in it ([#2039](https://github.com/tmac1973/haruspex/issues/2039)) ([b4638a3](https://github.com/tmac1973/haruspex/commit/b4638a39dc345a5641f1ff28009f69f9689d7c75))
* **preview:** let the agent see and read the preview window itself ([#2024](https://github.com/tmac1973/haruspex/issues/2024)) ([d1fc631](https://github.com/tmac1973/haruspex/commit/d1fc6315fe420b67f6af25d23586293d94c68373))
* **server:** add install-container.sh to set up the container with compose ([#2000](https://github.com/tmac1973/haruspex/issues/2000)) ([71dd452](https://github.com/tmac1973/haruspex/commit/71dd452028a89c7ea512a9b29c20045f358904a9))
* **server:** ship a compose file, and document remote inference ([#1997](https://github.com/tmac1973/haruspex/issues/1997)) ([2288d39](https://github.com/tmac1973/haruspex/commit/2288d39c7ecb3655d90933cd77edda6d7c7a47bf))
* **setup:** give 8 GB cards the 9B at 128k with the projector in RAM and a q4_0 cache ([#2026](https://github.com/tmac1973/haruspex/issues/2026)) ([b2e44d8](https://github.com/tmac1973/haruspex/commit/b2e44d8c4746116781b43381e1490713218a4c5e))


### Bug Fixes

* **agent:** end a turn whose tool panics, and stop fs reads panicking on bad ranges ([#2008](https://github.com/tmac1973/haruspex/issues/2008)) ([0d18371](https://github.com/tmac1973/haruspex/commit/0d18371d535302a77f0dec6dd49c0433f710cf11))
* **backup:** keep the Back up section's buttons inside its card at narrow widths ([#2032](https://github.com/tmac1973/haruspex/issues/2032)) ([992cc01](https://github.com/tmac1973/haruspex/commit/992cc01d6ddfbbcf1ab161205155bdd7cd506686))
* **backup:** open the SFTP key picker in ~/.ssh ([#2033](https://github.com/tmac1973/haruspex/issues/2033)) ([239e0d2](https://github.com/tmac1973/haruspex/commit/239e0d2e595aead61ed4ca9fd7758a6ef18bd5a0))
* **backup:** say when Back up now ends even after Settings is closed ([#2037](https://github.com/tmac1973/haruspex/issues/2037)) ([5ea243a](https://github.com/tmac1973/haruspex/commit/5ea243a16e89806e53d5cb944f1a0ea79300c614))
* **backup:** show the run that made a restored backup as finished, not interrupted ([#2035](https://github.com/tmac1973/haruspex/issues/2035)) ([a6c0688](https://github.com/tmac1973/haruspex/commit/a6c068808753de06dd8d714545e578fe50a9a0ae))
* **chat,shell:** keep a failed turn's steps on the message it answered ([#2019](https://github.com/tmac1973/haruspex/issues/2019)) ([dd1e0f3](https://github.com/tmac1973/haruspex/commit/dd1e0f32c90046c7008c670dbfafcd66b395cb90)), refs [#2018](https://github.com/tmac1973/haruspex/issues/2018)
* **code:** keep a failed turn's steps in the session view ([#2014](https://github.com/tmac1973/haruspex/issues/2014)) ([74d7c05](https://github.com/tmac1973/haruspex/commit/74d7c05a47eba98f925639d290c02462fe94bd0b)), refs [#2007](https://github.com/tmac1973/haruspex/issues/2007)
* **code:** name the folder plainly and take ~/ as home in refusals ([#2031](https://github.com/tmac1973/haruspex/issues/2031)) ([78b3b94](https://github.com/tmac1973/haruspex/commit/78b3b943dbf9a15147ba2b6df1df4da06490a8f4)), refs [#2030](https://github.com/tmac1973/haruspex/issues/2030)
* **code:** show the effort a session's model gets as its default ([#2004](https://github.com/tmac1973/haruspex/issues/2004)) ([0a029f8](https://github.com/tmac1973/haruspex/commit/0a029f8bfb4172c14d2706fe091c9498c484ab07))
* **code:** stop saying a new session can't leave its folder ([#2056](https://github.com/tmac1973/haruspex/issues/2056)) ([967ed60](https://github.com/tmac1973/haruspex/commit/967ed600957ed9ed05b1e82e5d0004cba8ee9f05))
* **email:** say so when no account matches the one asked for ([#2052](https://github.com/tmac1973/haruspex/issues/2052)) ([8117b9c](https://github.com/tmac1973/haruspex/commit/8117b9c4b7d4386209cfdfc59900511b12b2af0a))
* **inference:** save every listed model's levels on a probe ([#2001](https://github.com/tmac1973/haruspex/issues/2001)) ([ba20a3e](https://github.com/tmac1973/haruspex/commit/ba20a3e18a9e6fe343e78eddb5cabb949528a4e0))
* **inference:** treat an empty reasoning kwarg from toolchest as unset ([#2005](https://github.com/tmac1973/haruspex/issues/2005)) ([0bf94ce](https://github.com/tmac1973/haruspex/commit/0bf94ce3c32dd76c17b6c9288ebcebf3870773e5))
* **jobs:** delete a back up job's passphrase with the job ([#2003](https://github.com/tmac1973/haruspex/issues/2003)) ([4ec63db](https://github.com/tmac1973/haruspex/commit/4ec63db0d6cc36fd99b9aa92782efbe654964c8e))
* **jobs:** leave the Tokens card out of a run that uses no model ([#2038](https://github.com/tmac1973/haruspex/issues/2038)) ([f0a5d39](https://github.com/tmac1973/haruspex/commit/f0a5d399d7a3cfa4078a44f7e1861e8b34f510e0))
* **log:** keep every panic in the app log, and in agent-debug.log ([#2015](https://github.com/tmac1973/haruspex/issues/2015)) ([ca4eb12](https://github.com/tmac1973/haruspex/commit/ca4eb12646353bb70aa250b47a70130610dcdc96))
* **model-eval:** count a core turn's requests, prompt sizes and tools again ([#2023](https://github.com/tmac1973/haruspex/issues/2023)) ([eb26ae2](https://github.com/tmac1973/haruspex/commit/eb26ae24a2aace30276c037da6d7a8288aa7d59d))
* **owner:** accept a link address typed without https:// ([#2051](https://github.com/tmac1973/haruspex/issues/2051)) ([b5ff6ef](https://github.com/tmac1973/haruspex/commit/b5ff6efa48703e00eb3f6a01553f2b4720e47f99))
* **preview:** crop macOS preview pictures with square pixels, and test them in the real app ([#2028](https://github.com/tmac1973/haruspex/issues/2028)) ([67f4eb2](https://github.com/tmac1973/haruspex/commit/67f4eb2a42cd309f9a29d1fe4c511f70bbc66e04))
* **preview:** let WebView2 show the page in the preview window ([#2034](https://github.com/tmac1973/haruspex/issues/2034)) ([db36c55](https://github.com/tmac1973/haruspex/commit/db36c5507182fb96ac97d04c3ed88522a960c3a1))
* **security:** redact keys in Debug, fail closed without the Python proxy, ignore debug log vars in release ([#2041](https://github.com/tmac1973/haruspex/issues/2041)) ([30ba47a](https://github.com/tmac1973/haruspex/commit/30ba47a39c67453216871c227030c488025fa23e)), refs [#2040](https://github.com/tmac1973/haruspex/issues/2040)
* **settings:** lay out each saved model on two aligned lines ([#2002](https://github.com/tmac1973/haruspex/issues/2002)) ([12f2e54](https://github.com/tmac1973/haruspex/commit/12f2e5417c15d0e59df80830527a8bae67a2122e))
* **windows:** start nothing in preview and print windows ([#2036](https://github.com/tmac1973/haruspex/issues/2036)) ([0408016](https://github.com/tmac1973/haruspex/commit/0408016a63816cf822a4354c022acb0a25fe155b))


### Code Refactoring

* **ipc:** move 116 raw invoke calls onto typed rpc wrappers ([#2048](https://github.com/tmac1973/haruspex/issues/2048)) ([d32f749](https://github.com/tmac1973/haruspex/commit/d32f74988340fd6423021970780d1e6610174f9c)), refs [#2040](https://github.com/tmac1973/haruspex/issues/2040)
* **rust:** share the copied media, hash, think-block and link-host helpers ([#2043](https://github.com/tmac1973/haruspex/issues/2043)) ([814037f](https://github.com/tmac1973/haruspex/commit/814037f07a5f856d24c1af1637781220484db543)), refs [#2040](https://github.com/tmac1973/haruspex/issues/2040)
* **settings:** share the model-list controller and the URL, path and music helpers ([#2044](https://github.com/tmac1973/haruspex/issues/2044)) ([9e7b8ca](https://github.com/tmac1973/haruspex/commit/9e7b8caf56c17b58877db73173811d9ede196b56)), refs [#2040](https://github.com/tmac1973/haruspex/issues/2040)


### Documentation

* bring the README up to date and name the server image in release notes ([#1987](https://github.com/tmac1973/haruspex/issues/1987)) ([9eb4255](https://github.com/tmac1973/haruspex/commit/9eb4255af536fde3845a71561d1fa8d65bf3f93e))
* **guide:** say Rewind doesn't keep files outside the session's folder ([#2013](https://github.com/tmac1973/haruspex/issues/2013)) ([b437bcc](https://github.com/tmac1973/haruspex/commit/b437bcca4893291d563c59c6d95b33cbe1bf6e70))
* **skills:** run the Mac's e2e-app suite in the release test ([#2057](https://github.com/tmac1973/haruspex/issues/2057)) ([cc45bd4](https://github.com/tmac1973/haruspex/commit/cc45bd47c969618ff7961c1487ad8f4baff5d0b9))

## [0.3.2](https://github.com/tmac1973/haruspex/compare/v0.3.1...v0.3.2) (2026-12-20)


### Features

* **3d:** check_3d says what changed since the last check, and reports a clean pass briefly ([#1945](https://github.com/tmac1973/haruspex/issues/1945)) ([68c711e](https://github.com/tmac1973/haruspex/commit/68c711edeed6cd66185221f3473f0ac7042a62ab)), refs [#1617](https://github.com/tmac1973/haruspex/issues/1617)
* **editor:** open files dropped on an editor window ([#1943](https://github.com/tmac1973/haruspex/issues/1943)) ([9d42181](https://github.com/tmac1973/haruspex/commit/9d42181c1e6146f2eed5adc4311c8e102762345d))
* **home:** mark a message read when the Inbox opens it ([#1979](https://github.com/tmac1973/haruspex/issues/1979)) ([4dfba5f](https://github.com/tmac1973/haruspex/commit/4dfba5fc0196a759ae38919f70ca8819f6055561))
* **home:** read google calendar into upcoming meetings through the workspace card ([#1974](https://github.com/tmac1973/haruspex/issues/1974)) ([68359e7](https://github.com/tmac1973/haruspex/commit/68359e73f4327d474a79bf8f9a6ff6fcc311a9f7))
* **home:** show an email's web pictures on request, fetched through Rust ([#1975](https://github.com/tmac1973/haruspex/issues/1975)) ([65782f7](https://github.com/tmac1973/haruspex/commit/65782f7f6de970da59a82ff2fc42fcfb2f7fd1ce))
* **home:** show HTML email formatted, and add an Inbox to the Important emails card ([#1965](https://github.com/tmac1973/haruspex/issues/1965)) ([cb5afbe](https://github.com/tmac1973/haruspex/commit/cb5afbe82b73792315ef5ab3d730bb33bf252487))
* **integrations:** retire Sign in with Google, and add Google Contacts to the Workspace card ([#1967](https://github.com/tmac1973/haruspex/issues/1967)) ([9e85c59](https://github.com/tmac1973/haruspex/commit/9e85c59ce284e063ede6b3a4988e373ce312f019))
* **lists:** rename jobs, select Code sessions, and a row menu for other computers' notebooks ([#1947](https://github.com/tmac1973/haruspex/issues/1947)) ([1016f71](https://github.com/tmac1973/haruspex/commit/1016f7154408372eec7387aa8e2908ec1585a37f)), refs [#1290](https://github.com/tmac1973/haruspex/issues/1290)
* **mcp:** add Gmail to the Google Workspace card, unticked to begin with ([#1964](https://github.com/tmac1973/haruspex/issues/1964)) ([a84e3a5](https://github.com/tmac1973/haruspex/commit/a84e3a54719a6c1a59cb9b9050a92204d7f5ed36))
* **mcp:** add Google Workspace to the catalog, with one sign-in for every product ([#1963](https://github.com/tmac1973/haruspex/issues/1963)) ([1c31bb7](https://github.com/tmac1973/haruspex/commit/1c31bb73d575a5b97bc198ba1f739c862bab0b87))
* **mcp:** sign in to Google's Workspace MCP servers properly ([#1962](https://github.com/tmac1973/haruspex/issues/1962)) ([bd975b4](https://github.com/tmac1973/haruspex/commit/bd975b422d06687c3818c0a0c42d7b760a71dbed))
* **media:** add Make a test sound to Settings → Sound effects ([#1973](https://github.com/tmac1973/haruspex/issues/1973)) ([0739679](https://github.com/tmac1973/haruspex/commit/0739679c53ed7aa97871f5898223e398f878f3de))
* **media:** make sound effects in the background ([#1980](https://github.com/tmac1973/haruspex/issues/1980)) ([adad1ca](https://github.com/tmac1973/haruspex/commit/adad1cad42145e0da5a228cb5a41a975eda00115))
* **media:** make sound effects on llama-toolchest ([#1969](https://github.com/tmac1973/haruspex/issues/1969)) ([7e7d8c0](https://github.com/tmac1973/haruspex/commit/7e7d8c0b28e75d830be57f60245a82382b8c40f4))
* **media:** show Stable Audio's credit with its sound effects ([#1976](https://github.com/tmac1973/haruspex/issues/1976)) ([ec82e77](https://github.com/tmac1973/haruspex/commit/ec82e7736de144d57ea6aac04353abcc55639a2c))
* **music:** a list of music models, each call routed to the first that can ([#1953](https://github.com/tmac1973/haruspex/issues/1953)) ([71fc1bd](https://github.com/tmac1973/haruspex/commit/71fc1bd7b2e618d4b8f46dfd2657ae8c9ed4be15))
* **music:** covers that follow an ABC score, from a file or a song ACE Music made ([#1955](https://github.com/tmac1973/haruspex/issues/1955)) ([1b9910f](https://github.com/tmac1973/haruspex/commit/1b9910fb32bcb846ae863cc1a806378fa87f7803))
* **music:** read what toolchest says a music model takes, and make songs up to 10 minutes ([#1954](https://github.com/tmac1973/haruspex/issues/1954)) ([743f431](https://github.com/tmac1973/haruspex/commit/743f431bf8b0348e5f9a7de00e626ab4ac4c50d0))
* **music:** retake an ACE Music song, keeping its start and writing the rest again ([#1957](https://github.com/tmac1973/haruspex/issues/1957)) ([6d0da3b](https://github.com/tmac1973/haruspex/commit/6d0da3b8926e43fbaf57636b89db49083ca37a72))
* **server:** play a finished render in a browser ([#1937](https://github.com/tmac1973/haruspex/issues/1937)) ([7287325](https://github.com/tmac1973/haruspex/commit/7287325eefb37a55d59f4e112e1dbe1b1b1b2820)), refs [#1753](https://github.com/tmac1973/haruspex/issues/1753)


### Bug Fixes

* **agent:** ask a model cut off while thinking to act, not to synthesise ([#1977](https://github.com/tmac1973/haruspex/issues/1977)) ([55f8435](https://github.com/tmac1973/haruspex/commit/55f84356466cc6bb168185e0f1fc61c7e803e459))
* **build:** name shipped skills by CARGO_MANIFEST_DIR, not an absolute path ([#1982](https://github.com/tmac1973/haruspex/issues/1982)) ([4d79165](https://github.com/tmac1973/haruspex/commit/4d79165d6e399d57f3b05cc662a48ac9e1247893))
* **camera:** keep a dismissed alert's rule through an open form's save, and drop a stale paused email ([#1940](https://github.com/tmac1973/haruspex/issues/1940)) ([12b59ae](https://github.com/tmac1973/haruspex/commit/12b59ae88e0b37f6dfee19937ff46bc66e5da6da))
* **chat:** fold a finished picture, song or clip's task card into its step ([#1934](https://github.com/tmac1973/haruspex/issues/1934)) ([e3cfb41](https://github.com/tmac1973/haruspex/commit/e3cfb41240564b32eca80b1ee329964f175e48bf))
* **chat:** reasoning after a tool round stays out of the answer ([#1936](https://github.com/tmac1973/haruspex/issues/1936)) ([ed0a307](https://github.com/tmac1973/haruspex/commit/ed0a307e8560ea9626d67eb507638d0c2729e825))
* **code:** keep npm's dev PATH out of commands; drop a session button that did nothing ([#1981](https://github.com/tmac1973/haruspex/issues/1981)) ([a7624e6](https://github.com/tmac1973/haruspex/commit/a7624e6dfbed0bc5064c9b5b0075ec04de191940))
* **code:** tell a turn with no step limit that it has none ([#1970](https://github.com/tmac1973/haruspex/issues/1970)) ([48ea8d3](https://github.com/tmac1973/haruspex/commit/48ea8d377fd7705e745059983e1a7be40c48f46b))
* **home:** read Google Calendar's events where its MCP server puts them ([#1978](https://github.com/tmac1973/haruspex/issues/1978)) ([18a294c](https://github.com/tmac1973/haruspex/commit/18a294c12b8de1638cdcbf8d4ac359b0ed63a8ea))
* **inference:** warn when a model needs system RAM, read llama-server's projector, and fix model-eval's search-memory check ([#1946](https://github.com/tmac1973/haruspex/issues/1946)) ([b9bf79b](https://github.com/tmac1973/haruspex/commit/b9bf79b25e67746deedbf74c9fec908a2884953a)), refs [#397](https://github.com/tmac1973/haruspex/issues/397)
* **mcp:** a second connect to a remote server waits for the first, not fails ([#1971](https://github.com/tmac1973/haruspex/issues/1971)) ([7a0798c](https://github.com/tmac1973/haruspex/commit/7a0798c223cde16e4fe1e39ba8de154a957efa6e))
* **media:** delete a stopped llama-toolchest job, not only cancel it ([#1983](https://github.com/tmac1973/haruspex/issues/1983)) ([47b7f24](https://github.com/tmac1973/haruspex/commit/47b7f249524223a02306a201bf8e3d561291f645))
* **music:** match the style_reference refusal and hide the backend hint once one is picked ([#1935](https://github.com/tmac1973/haruspex/issues/1935)) ([2648035](https://github.com/tmac1973/haruspex/commit/26480354911d31740205d9a9cf022e94e5ac0ff9))
* **music:** send toolchest a WAV of a FLAC or OGG song, show starting, flag short songs ([#1942](https://github.com/tmac1973/haruspex/issues/1942)) ([0d39484](https://github.com/tmac1973/haruspex/commit/0d39484cffdf241fb02adf899023f91020352b43))
* **peers:** show markdown pictures in another computer's answers ([#1941](https://github.com/tmac1973/haruspex/issues/1941)) ([ed8048e](https://github.com/tmac1973/haruspex/commit/ed8048e8c18db3c4b9aecb5809304e48ea0fab5b))
* **shell:** give fish and zsh command blocks run and paste buttons ([#1938](https://github.com/tmac1973/haruspex/issues/1938)) ([0ee8885](https://github.com/tmac1973/haruspex/commit/0ee8885f2fb75719302a5dd6503826869bafe5f2))
* **shell:** tell core when the previous turn went unanswered ([#1961](https://github.com/tmac1973/haruspex/issues/1961)) ([6d74e61](https://github.com/tmac1973/haruspex/commit/6d74e61e66a5e31d0cdc959ca2a964f9f3fe9ef2))
* **updates:** an AUR install names pacman instead of linking to GitHub ([#1944](https://github.com/tmac1973/haruspex/issues/1944)) ([8358d4f](https://github.com/tmac1973/haruspex/commit/8358d4fa92d99f8fd78d17637ea85d92333f2b5d))


### Code Refactoring

* **3d:** check_3d runs on the 3d_model_checker_core package ([#1951](https://github.com/tmac1973/haruspex/issues/1951)) ([1c63f40](https://github.com/tmac1973/haruspex/commit/1c63f4039c66fddf210995f18a93e5736410c8f8))
* **models:** drop the legacy registry; a retired model finds its projector by name ([#1950](https://github.com/tmac1973/haruspex/issues/1950)) ([a42d25c](https://github.com/tmac1973/haruspex/commit/a42d25c096d017f09f2b61d91418eb0021e78493)), refs [#397](https://github.com/tmac1973/haruspex/issues/397)
* **music:** seed the music list once at startup, and stop reading the old fields ([#1960](https://github.com/tmac1973/haruspex/issues/1960)) ([4b33949](https://github.com/tmac1973/haruspex/commit/4b33949356b45a1e7866df9940523661bd30c0b0))


### Documentation

* **guide:** say Google Contacts gives names and email addresses only ([#1972](https://github.com/tmac1973/haruspex/issues/1972)) ([f221ff4](https://github.com/tmac1973/haruspex/commit/f221ff408345b19ac32a756f61a298cbf0e08ddf))

## [0.3.1](https://github.com/tmac1973/haruspex/compare/v0.3.0...v0.3.1) (2026-12-18)


### Features

* **models:** recommend Qwen4 35B-A3B for 16 GB cards with 32 GB of RAM ([#1926](https://github.com/tmac1973/haruspex/issues/1926)) ([3a527e9](https://github.com/tmac1973/haruspex/commit/3a527e9ac57892c6623cf293924dab02dc896b28))
* **models:** recommend qwen4 35B-A3B for 24 and 32 GB cards ([#1927](https://github.com/tmac1973/haruspex/issues/1927)) ([3bd32c5](https://github.com/tmac1973/haruspex/commit/3bd32c5034492ac2e0b77260573749ce58743ac7))
* **models:** recommend spark-X2.6 4B for small cards and integrated graphics ([#1928](https://github.com/tmac1973/haruspex/issues/1928)) ([f22ad5b](https://github.com/tmac1973/haruspex/commit/f22ad5bb0f419883df6dab9daed8d057541445b5))
* **models:** recommend Ternary Bonsai 2.5 27B for 16 GB cards ([#1924](https://github.com/tmac1973/haruspex/issues/1924)) ([a10e4f5](https://github.com/tmac1973/haruspex/commit/a10e4f53e26c26ae70370dc95012fdcb7cd53b88))
* **music:** support ace music on llama-toolchest, with its credit on every song ([#1931](https://github.com/tmac1973/haruspex/issues/1931)) ([379f76b](https://github.com/tmac1973/haruspex/commit/379f76ba1d9bad8bbbb87c4d5897a94e5745c6bb))
* **server:** ship an install script in the server tarball ([#1917](https://github.com/tmac1973/haruspex/issues/1917)) ([9536c33](https://github.com/tmac1973/haruspex/commit/9536c33005e9605370dc601ce5004b71437309a5))


### Bug Fixes

* **models:** count what llama.cpp actually puts in VRAM ([#1925](https://github.com/tmac1973/haruspex/issues/1925)) ([adf46f7](https://github.com/tmac1973/haruspex/commit/adf46f7666daa32f620e963c7970f4a4ecd39cb2))
* **owner:** serve the web client from the assets built into the app ([#1918](https://github.com/tmac1973/haruspex/issues/1918)) ([b456cc3](https://github.com/tmac1973/haruspex/commit/b456cc398888e520cd7e2fe61227e82b81952418))
* **remote:** leave zoom to the browser so the chat box stays on screen ([#1929](https://github.com/tmac1973/haruspex/issues/1929)) ([58db819](https://github.com/tmac1973/haruspex/commit/58db819128d5e12b5fef68d5f76c6f95a2c811ab))


### Performance Improvements

* **server:** read prompts faster when MoE experts spill to system RAM ([#1930](https://github.com/tmac1973/haruspex/issues/1930)) ([585fdf5](https://github.com/tmac1973/haruspex/commit/585fdf545d48132ca9cee3200d63c5159822144f))

## [0.3.0](https://github.com/tmac1973/haruspex/compare/v0.2.28...v0.3.0) (2026-12-17)


### ⚠ BREAKING CHANGES

* switch tray close to destroy WebView, remove Chromium throttling flags, and finalize 0.3.0 docs ([#1535](https://github.com/tmac1973/haruspex/issues/1535))

### Features

* 2026-12-02 architecture review bugs (B1-B7) and improvements (I1-I6) ([#1520](https://github.com/tmac1973/haruspex/issues/1520)) ([e98aba7](https://github.com/tmac1973/haruspex/commit/e98aba780f2ea475720465307d0dd64a7ce2dde4))
* **3d:** support native Three.js inspection without GLB export ([#1531](https://github.com/tmac1973/haruspex/issues/1531)) ([75034f0](https://github.com/tmac1973/haruspex/commit/75034f082214f630cfed12535adc505801f6d74c))
* **app:** install updates from the header notice ([#1855](https://github.com/tmac1973/haruspex/issues/1855)) ([749a248](https://github.com/tmac1973/haruspex/commit/749a248eac29184d28871dfbc3681438f3bfde3d))
* **chat:** cut over Desktop Chat, Notebooks, and memory pipeline to haruspex-core ([#1530](https://github.com/tmac1973/haruspex/issues/1530)) ([3cd5ced](https://github.com/tmac1973/haruspex/commit/3cd5ced741045922138e56bbe3769e9794d93e65))
* check_3d for a job or remote turn runs in the main window while it is open ([#1644](https://github.com/tmac1973/haruspex/issues/1644)) ([64305d8](https://github.com/tmac1973/haruspex/commit/64305d891b1a5dafb3c66cf84efda4e0303b8d2a))
* **code-shell:** cut over Desktop Shell and Code tabs to haruspex-core ([#1532](https://github.com/tmac1973/haruspex/issues/1532)) ([b5526a1](https://github.com/tmac1973/haruspex/commit/b5526a126d509a3fae448cc4154700f5a9df0381))
* **code:** background and watched commands in core turns ([#1606](https://github.com/tmac1973/haruspex/issues/1606)) ([4a872f9](https://github.com/tmac1973/haruspex/commit/4a872f933eccaf0dcf8ba96525e26b5c9edfa23f))
* **code:** check_3d with no window, in a headless Chromium ([#1574](https://github.com/tmac1973/haruspex/issues/1574)) ([871449f](https://github.com/tmac1973/haruspex/commit/871449f1c39cd391548d14ebab4bdbb49a5554b4))
* **code:** name a session in core after its first turn, and let a browser trigger memory extraction ([#1795](https://github.com/tmac1973/haruspex/issues/1795)) ([eaf92b9](https://github.com/tmac1973/haruspex/commit/eaf92b9b11a1da6d8c5e82d1020f2fa8764b4ccd))
* **code:** subtask cards from core, with stop ([#1689](https://github.com/tmac1973/haruspex/issues/1689)) ([e688189](https://github.com/tmac1973/haruspex/commit/e688189320457cf1b8318dc1e364b8aed3a799c6))
* **code:** WSL sessions run in core ([#1604](https://github.com/tmac1973/haruspex/issues/1604)) ([706818b](https://github.com/tmac1973/haruspex/commit/706818b24da4c786bc5ca6b30301de2188a125d0))
* **core:** a chart card reads with the numbers it draws ([#1673](https://github.com/tmac1973/haruspex/issues/1673)) ([5053c73](https://github.com/tmac1973/haruspex/commit/5053c73c8b1c1f7523031dc7c7ffca995fab92bd))
* **core:** a chat or code session applies speech edits and saves a voice with no window ([#1703](https://github.com/tmac1973/haruspex/issues/1703)) ([dd0e06a](https://github.com/tmac1973/haruspex/commit/dd0e06a29b200cf22ea7ffd6f1fe34fb5fcaeec7))
* **core:** a chat or code session cuts and renders a video project with no window ([#1701](https://github.com/tmac1973/haruspex/issues/1701)) ([25be7f7](https://github.com/tmac1973/haruspex/commit/25be7f7f7aa0c75c29ea8ed1d48d735011b1f790))
* **core:** a chat or code session looks at footage with no window ([#1700](https://github.com/tmac1973/haruspex/issues/1700)) ([ad5ec27](https://github.com/tmac1973/haruspex/commit/ad5ec272cbbd611e2f99b4ba78dadf021bbeebf9))
* **core:** a chat or code session transcribes footage with no window ([#1702](https://github.com/tmac1973/haruspex/issues/1702)) ([4805d74](https://github.com/tmac1973/haruspex/commit/4805d74ebcc9ddfe4716ecfd880bc82b5eb4313d))
* **core:** a headless 3D judge, turn hooks, draw_texture ([#1576](https://github.com/tmac1973/haruspex/issues/1576)) ([7cb9bc6](https://github.com/tmac1973/haruspex/commit/7cb9bc65921dffdec2997ece7c05a15451b9e845))
* **core:** a turn keeps a file or a picture as a notebook card ([#1669](https://github.com/tmac1973/haruspex/issues/1669)) ([c670f69](https://github.com/tmac1973/haruspex/commit/c670f69124b7b624304b837d1165171971eba6e8))
* **core:** a turn that defers holds each mcp server back as a family for load_tools ([#1656](https://github.com/tmac1973/haruspex/issues/1656)) ([1a2e569](https://github.com/tmac1973/haruspex/commit/1a2e569cbef7f2b9590e0a4d793cd7be1f582d16))
* **core:** a user's chats live behind their UserScope ([#1803](https://github.com/tmac1973/haruspex/issues/1803)) ([aa365d0](https://github.com/tmac1973/haruspex/commit/aa365d073f09dcb16876d8a2359903be38df3452))
* **core:** a user's files are found through their scope ([#1812](https://github.com/tmac1973/haruspex/issues/1812)) ([4621599](https://github.com/tmac1973/haruspex/commit/4621599637c0c1c4a7d9a254f143893e036ffba2))
* **core:** add HaruspexCore facade, Rust agent loop, native tools, and pluggable delegates ([#1528](https://github.com/tmac1973/haruspex/issues/1528)) ([a1d0245](https://github.com/tmac1973/haruspex/commit/a1d0245c96383862d5ba8fb71ec1ceeda6ddd62c))
* **core:** an image host for jobs, and the asset job's pure modules ([#1570](https://github.com/tmac1973/haruspex/issues/1570)) ([96045d4](https://github.com/tmac1973/haruspex/commit/96045d47614e36e1f472ddd67d6765b46e55f489))
* **core:** background subtasks run on after their turn ([#1691](https://github.com/tmac1973/haruspex/issues/1691)) ([ee67b17](https://github.com/tmac1973/haruspex/commit/ee67b172dfcf24c1c7163782d3842dca02167111))
* **core:** background task cards and notices work in a browser over remote control ([#1698](https://github.com/tmac1973/haruspex/issues/1698)) ([9a97f1e](https://github.com/tmac1973/haruspex/commit/9a97f1ef5d13812050ae0ef7511c9e5cdc437e5b))
* **core:** background tasks and email and GitHub requests live behind a user's scope ([#1811](https://github.com/tmac1973/haruspex/issues/1811)) ([af854f5](https://github.com/tmac1973/haruspex/commit/af854f52328ae424377a646c0ed12df4316dadd3))
* **core:** code sessions, pictures and sounds live behind a user's scope ([#1806](https://github.com/tmac1973/haruspex/issues/1806)) ([b0e9f19](https://github.com/tmac1973/haruspex/commit/b0e9f198afd2db83d895f2ac6d2cd33e7e0c5deb))
* **core:** code subtasks only read, follow the steps setting and cap their report ([#1687](https://github.com/tmac1973/haruspex/issues/1687)) ([16023ad](https://github.com/tmac1973/haruspex/commit/16023adc420d0fa394afbc47611580619d1959f2))
* **core:** count openrouter spend in core, so runs with no window add to it ([#1681](https://github.com/tmac1973/haruspex/issues/1681)) ([b60af5a](https://github.com/tmac1973/haruspex/commit/b60af5a79e04c3c8406edd7cf90661612cf4cb94))
* **core:** create haruspex-core workspace crate and typed ts-rs RPC generator ([#1524](https://github.com/tmac1973/haruspex/issues/1524)) ([e54c2f0](https://github.com/tmac1973/haruspex/commit/e54c2f0b54330c3b979b95605db66205777b2bce))
* **core:** delegate_3d runs in core and waits for its report ([#1693](https://github.com/tmac1973/haruspex/issues/1693)) ([d551d1f](https://github.com/tmac1973/haruspex/commit/d551d1f72b00638b9ec9948b944b009d5b2734f6))
* **core:** delegate_3d runs in the background unless asked to wait ([#1694](https://github.com/tmac1973/haruspex/issues/1694)) ([2be563b](https://github.com/tmac1973/haruspex/commit/2be563b42a4667457d820cda911f2189cecb36a3))
* **core:** documents, spreadsheets and slide decks are built with no window on the bundled node ([#1699](https://github.com/tmac1973/haruspex/issues/1699)) ([28bbef2](https://github.com/tmac1973/haruspex/commit/28bbef2bc97b86b63d1968e0f9cc25d6908b2ec5))
* **core:** edit_image's area and extend run with no window ([#1677](https://github.com/tmac1973/haruspex/issues/1677)) ([59e57a0](https://github.com/tmac1973/haruspex/commit/59e57a06a086c338b933a851c4a1fe72322c4e23))
* **core:** generate_video and upscale_video run in the background with no window ([#1696](https://github.com/tmac1973/haruspex/issues/1696)) ([e8eedfd](https://github.com/tmac1973/haruspex/commit/e8eedfd8328a510d6e34ae76d26cb4f2059bc1c5))
* **core:** guest chat on the unified server ([#1634](https://github.com/tmac1973/haruspex/issues/1634)) ([ecb8d7b](https://github.com/tmac1973/haruspex/commit/ecb8d7b2c9bf0578ea86c33866758039ae5bcd8b))
* **core:** image tools read attached pictures with no window ([#1676](https://github.com/tmac1973/haruspex/issues/1676)) ([e432e00](https://github.com/tmac1973/haruspex/commit/e432e00932769f49174ef9564f65f57c467970c4))
* **core:** jobs, runs and Home cards live behind a user's scope ([#1807](https://github.com/tmac1973/haruspex/issues/1807)) ([b988506](https://github.com/tmac1973/haruspex/commit/b988506b5385105f96bb7f55f5c78a20e17ed6ce))
* **core:** keep what a video model can do when generate_video runs with no window ([#1680](https://github.com/tmac1973/haruspex/issues/1680)) ([fd1069b](https://github.com/tmac1973/haruspex/commit/fd1069bf5e57c425c7527ce28e6d7eb3ab012d88))
* **core:** keep what an image model or upscaler can do when the image tools run with no window ([#1695](https://github.com/tmac1973/haruspex/issues/1695)) ([1e04457](https://github.com/tmac1973/haruspex/commit/1e04457cdac4ee84901b9e246cba50294f777525))
* **core:** Load tools when needed decides which turns defer their tools ([#1618](https://github.com/tmac1973/haruspex/issues/1618)) ([aec5141](https://github.com/tmac1973/haruspex/commit/aec514161bb1b470e37da0e8bb6ed7b0cc78c214))
* **core:** memories and saved prompts live behind a user's scope ([#1809](https://github.com/tmac1973/haruspex/issues/1809)) ([30a439a](https://github.com/tmac1973/haruspex/commit/30a439ae7fdcf21249484f9b1c81eb5b58aa389b))
* **core:** move Model Catalog to haruspex-core and add Rust inference client and EventBus ([#1527](https://github.com/tmac1973/haruspex/issues/1527)) ([7e248cd](https://github.com/tmac1973/haruspex/commit/7e248cdc186da09436ea0469d3d2a39b030c219e))
* **core:** music, speech and media commands for jobs ([#1584](https://github.com/tmac1973/haruspex/issues/1584)) ([626aae7](https://github.com/tmac1973/haruspex/commit/626aae77136c5cf1164de3743cf20e95e287c564))
* **core:** notebook_search finds cards by meaning when semantic search is on ([#1665](https://github.com/tmac1973/haruspex/issues/1665)) ([17c66e2](https://github.com/tmac1973/haruspex/commit/17c66e22059e96d9c58a13f41933548aae446f08))
* **core:** notebooks live behind a user's scope ([#1808](https://github.com/tmac1973/haruspex/issues/1808)) ([1765ebf](https://github.com/tmac1973/haruspex/commit/1765ebfb577a82072b96708ae12c4c4c76428cf7))
* **core:** pdf pages and document previews are drawn with no window ([#1704](https://github.com/tmac1973/haruspex/issues/1704)) ([c63d65b](https://github.com/tmac1973/haruspex/commit/c63d65b2ddb50ee60461b39c2c9d5b75ab03473f))
* **core:** pictures and songs asked for in the background run there with no window ([#1697](https://github.com/tmac1973/haruspex/issues/1697)) ([c456df3](https://github.com/tmac1973/haruspex/commit/c456df36e5b60a0c3357b121ffae2e80acf3acb9))
* **core:** run MCP tools in core turns as the window runs them ([#1549](https://github.com/tmac1973/haruspex/issues/1549)) ([48d5ae3](https://github.com/tmac1973/haruspex/commit/48d5ae39a9ee0486c68ee466bc11e389e0d52acc))
* **core:** show the style anchor in the question that approves it ([#1573](https://github.com/tmac1973/haruspex/issues/1573)) ([bb740c8](https://github.com/tmac1973/haruspex/commit/bb740c8af77205bff6596534dc21d064c953cc30))
* **core:** the 3D models job's pure modules ([#1575](https://github.com/tmac1973/haruspex/issues/1575)) ([9a89b71](https://github.com/tmac1973/haruspex/commit/9a89b714949c372cbd1453823b3d97a4b6a62dc4))
* **core:** the 3D models job's run ([#1577](https://github.com/tmac1973/haruspex/issues/1577)) ([708ed07](https://github.com/tmac1973/haruspex/commit/708ed07dc4edf361fd20fb35c2a18940038f7bc5))
* **core:** the asset job's run, report, review and hand-off ([#1572](https://github.com/tmac1973/haruspex/issues/1572)) ([6e6591c](https://github.com/tmac1973/haruspex/commit/6e6591c7903a93ce758c1d7a3033ae96f233c335))
* **core:** the asset job's stages: anchor, generation, sheets, gate, textures ([#1571](https://github.com/tmac1973/haruspex/issues/1571)) ([a92547c](https://github.com/tmac1973/haruspex/commit/a92547c6f88ec685b8bf66c20adc4269f274f63d))
* **core:** the video sequence job's run, with integration tests ([#1587](https://github.com/tmac1973/haruspex/issues/1587)) ([2f5d8e1](https://github.com/tmac1973/haruspex/commit/2f5d8e102e4fdbf05a99b048799429f7ce77689a))
* **core:** the video sequence job's stages ([#1586](https://github.com/tmac1973/haruspex/issues/1586)) ([3dc3d2c](https://github.com/tmac1973/haruspex/commit/3dc3d2c88482886e7fffc2d4c1af259d064cc806))
* **core:** the video sequence spec and the job's pure modules ([#1585](https://github.com/tmac1973/haruspex/issues/1585)) ([f38777c](https://github.com/tmac1973/haruspex/commit/f38777c9637fa26e250f33d85455efd876c758c0))
* **core:** upscale_image runs with no window ([#1675](https://github.com/tmac1973/haruspex/issues/1675)) ([1a93ba6](https://github.com/tmac1973/haruspex/commit/1a93ba6f99c15bbd8390511ce4d50542007b7d2f))
* **core:** upscale_video runs with no window ([#1683](https://github.com/tmac1973/haruspex/issues/1683)) ([dab0232](https://github.com/tmac1973/haruspex/commit/dab0232091d5efe9695c1ec0307ff592751939c5))
* **core:** writing subtasks work in their own worktree ([#1690](https://github.com/tmac1973/haruspex/issues/1690)) ([f7b2ccb](https://github.com/tmac1973/haruspex/commit/f7b2ccbdb05504836d8325b41c71c23ef1a5a539))
* **db:** keep a schema version, refuse a newer database, back up before upgrading ([#1787](https://github.com/tmac1973/haruspex/issues/1787)) ([caa3bf8](https://github.com/tmac1973/haruspex/commit/caa3bf8ff996ea74d7533799701d0022985f2cee))
* guest chat moves to the unified server ([#1637](https://github.com/tmac1973/haruspex/issues/1637)) ([2212a51](https://github.com/tmac1973/haruspex/commit/2212a514acd5984ea8fa54eb4a80b35ea1f07b24))
* haruspex-core cutover, unified SvelteKit UI, host uv Python sandbox & remote shell ([#1539](https://github.com/tmac1973/haruspex/issues/1539)) ([f06044f](https://github.com/tmac1973/haruspex/commit/f06044f41eb8826b9dfe794747624ae2895e4620))
* **inference:** amazon bedrock as a remote server, with its model list ([#1668](https://github.com/tmac1973/haruspex/issues/1668)) ([10b96c1](https://github.com/tmac1973/haruspex/commit/10b96c16c68e516b1eeb05f2ed91171a616960d5))
* **jobs:** guided_planning in core takes a planning skill and chains into coding ([#1562](https://github.com/tmac1973/haruspex/issues/1562)) ([0e584ca](https://github.com/tmac1973/haruspex/commit/0e584cae7a881dde40618e8bd799337d19257f4c))
* **jobs:** move scheduler and 8 unattended job pipelines to haruspex-core ([#1529](https://github.com/tmac1973/haruspex/issues/1529)) ([e8db7d2](https://github.com/tmac1973/haruspex/commit/e8db7d220f9c906cd02ac6b80b148dadd5702832))
* **jobs:** port github_requests' check, claim, investigate and post to core ([#1557](https://github.com/tmac1973/haruspex/issues/1557)) ([c18ebb3](https://github.com/tmac1973/haruspex/commit/c18ebb3d14d1ee2301da8c9e0e9bd7381436342c))
* **jobs:** port github_requests' fix stages to core ([#1558](https://github.com/tmac1973/haruspex/issues/1558)) ([47d48f6](https://github.com/tmac1973/haruspex/commit/47d48f69ef3d421a8be5bcccf27876cffdc10548))
* **jobs:** port remaining 5 heavy multi-stage pipelines to haruspex-core ([#1533](https://github.com/tmac1973/haruspex/issues/1533)) ([b640306](https://github.com/tmac1973/haruspex/commit/b6403064106c1f78012790e1b9bba9fb32ae22b0))
* **jobs:** run autonomous_coding and github_requests in core ([#1559](https://github.com/tmac1973/haruspex/issues/1559)) ([e513cc9](https://github.com/tmac1973/haruspex/commit/e513cc9542d43bbe9e6f20be04917cc1885425aa))
* **jobs:** run guided planning, asset generation and 3D models in core ([#1578](https://github.com/tmac1973/haruspex/issues/1578)) ([f6aa70d](https://github.com/tmac1973/haruspex/commit/f6aa70d92a71d36ea1e3014d1ce4778c12157ccd))
* **jobs:** run the video sequence job in core ([#1588](https://github.com/tmac1973/haruspex/issues/1588)) ([2bc8dd7](https://github.com/tmac1973/haruspex/commit/2bc8dd70f8dcd6d6bd4e116beae647b106bdd3c0))
* **jobs:** save core job results to notebooks, and tell the window ([#1561](https://github.com/tmac1973/haruspex/issues/1561)) ([79e6169](https://github.com/tmac1973/haruspex/commit/79e61694cef1c3e5421ae002876cec9660ace628))
* **mcp:** sign in to a hosted MCP server from a browser on another device ([#1793](https://github.com/tmac1973/haruspex/issues/1793)) ([d5557fa](https://github.com/tmac1973/haruspex/commit/d5557fa90e295f9313b6c2da009de293e342add6))
* **media:** draw pictures with no window on the bundled engine and OpenRouter ([#1567](https://github.com/tmac1973/haruspex/issues/1567)) ([dd666f3](https://github.com/tmac1973/haruspex/commit/dd666f3b2927642139a5ad0a792a11840c041545))
* **media:** edit pictures with no window, and edit for jobs ([#1581](https://github.com/tmac1973/haruspex/issues/1581)) ([15beef4](https://github.com/tmac1973/haruspex/commit/15beef4457b40f4a0a539f402a3ac4fc55cdb34c))
* **media:** make video clips with no window, and a video host for jobs ([#1579](https://github.com/tmac1973/haruspex/issues/1579)) ([cc9037e](https://github.com/tmac1973/haruspex/commit/cc9037e43673d2aa5e08e6a4043ca4463e800a80))
* **memory:** core recalls, extracts and saves memories with embeddings, and the window's extractor moves into core ([#1600](https://github.com/tmac1973/haruspex/issues/1600)) ([ab3419a](https://github.com/tmac1973/haruspex/commit/ab3419a9157020119e098a8ac07e326edadd96f2))
* **music:** borrow a song's sound with no window ([#1727](https://github.com/tmac1973/haruspex/issues/1727)) ([91c8fac](https://github.com/tmac1973/haruspex/commit/91c8fac296133b9d2e60bfe42f889092d2ea26c3))
* **music:** make ace-server songs with no window ([#1726](https://github.com/tmac1973/haruspex/issues/1726)) ([7408ec0](https://github.com/tmac1973/haruspex/commit/7408ec0703603d46083ea867a2f9860df895653f))
* openrouter's key check works from a browser, through the host ([#1664](https://github.com/tmac1973/haruspex/issues/1664)) ([0ee39c8](https://github.com/tmac1973/haruspex/commit/0ee39c8c6884e7ac067406ce38e9e5395ec7585e))
* python cards run as one script, in the window and in core, which runs an agent's card once ([#1672](https://github.com/tmac1973/haruspex/issues/1672)) ([ed6b88e](https://github.com/tmac1973/haruspex/commit/ed6b88e9ee347628bff69a70432ddd86600db57f))
* **python:** ruff checks run_python's code before it runs ([#1863](https://github.com/tmac1973/haruspex/issues/1863)) ([5d12474](https://github.com/tmac1973/haruspex/commit/5d12474958eb9bbefe9a149f2b20589d06fec20c))
* replace the piacenza liver icon with the aperture logo ([#1679](https://github.com/tmac1973/haruspex/issues/1679)) ([b981ad1](https://github.com/tmac1973/haruspex/commit/b981ad12cd7da341dd538be189542ce9e61a808d)), closes [#1678](https://github.com/tmac1973/haruspex/issues/1678)
* **sandbox:** run Python in an AppContainer on Windows ([#1552](https://github.com/tmac1973/haruspex/issues/1552)) ([c156cbe](https://github.com/tmac1973/haruspex/commit/c156cbe98b69750d67f0c8d776364d0a57bb984d))
* **sandbox:** run run_command's network sandbox on Windows in an AppContainer ([#1725](https://github.com/tmac1973/haruspex/issues/1725)) ([f931881](https://github.com/tmac1973/haruspex/commit/f931881651db5545a172641b33eb35ffc6d4d401))
* **server:** a browser's folder picker can make a new folder ([#1901](https://github.com/tmac1973/haruspex/issues/1901)) ([37ff723](https://github.com/tmac1973/haruspex/commit/37ff72307e752a3c88812fc44c8a3f2a043c2aea))
* **server:** a code session's pr badge and auto-fix from a browser ([#1864](https://github.com/tmac1973/haruspex/issues/1864)) ([6f9b8ab](https://github.com/tmac1973/haruspex/commit/6f9b8abd299717d3aa9d3050c5066dc13ce4fc26))
* **server:** a config file, and Prometheus metrics behind their own token ([#1844](https://github.com/tmac1973/haruspex/issues/1844)) ([7fcb433](https://github.com/tmac1973/haruspex/commit/7fcb4337bebe5d266e5338a4e334228164baf5e2))
* **server:** a container image, pushed to GHCR when a release is published ([#1843](https://github.com/tmac1973/haruspex/issues/1843)) ([ce8a539](https://github.com/tmac1973/haruspex/commit/ce8a539b3a81b32479dee93799655a4ec362e1f7))
* **server:** a linux tarball with a systemd unit ([#1751](https://github.com/tmac1973/haruspex/issues/1751)) ([b084c48](https://github.com/tmac1973/haruspex/commit/b084c48449483eecaa2e12b0a719776d705f2a1b))
* **server:** a notice turn asks the page that follows it, and a stale save keeps it ([#1861](https://github.com/tmac1973/haruspex/issues/1861)) ([9e78914](https://github.com/tmac1973/haruspex/commit/9e7891491a8839d5000ed172d70328cf8deb6c6c))
* **server:** a terminal of their own for users who aren't admins ([#1820](https://github.com/tmac1973/haruspex/issues/1820)) ([b7dc875](https://github.com/tmac1973/haruspex/commit/b7dc875b07d094c35f290e13cc9cc3d9accdd837))
* **server:** a user's job runs hold their commands to their folders ([#1823](https://github.com/tmac1973/haruspex/issues/1823)) ([5c93336](https://github.com/tmac1973/haruspex/commit/5c933363dab1cd57c29142da77de361bdcf295f1))
* **server:** add haruspex-server, the core and services with no window ([#1724](https://github.com/tmac1973/haruspex/issues/1724)) ([8bcf48e](https://github.com/tmac1973/haruspex/commit/8bcf48e6c8f3f352f0f7970fe78d7e02c359755e))
* **server:** an open Code session follows a notice turn as its own ([#1850](https://github.com/tmac1973/haruspex/issues/1850)) ([7b3ed36](https://github.com/tmac1973/haruspex/commit/7b3ed361073ccb376982584cc6cb26896b6d7c8a))
* **server:** back up and restore the whole instance ([#1791](https://github.com/tmac1973/haruspex/issues/1791)) ([be5786d](https://github.com/tmac1973/haruspex/commit/be5786df546aeaff2e85e588a193b76b27675a9d))
* **server:** close llama-server's cors on the server ([#1740](https://github.com/tmac1973/haruspex/issues/1740)) ([58a21c7](https://github.com/tmac1973/haruspex/commit/58a21c7fb2bf38424b42a9f57d267373c433d458))
* **server:** code checkpoints, folder leases and worktrees on the server ([#1738](https://github.com/tmac1973/haruspex/issues/1738)) ([cd8831b](https://github.com/tmac1973/haruspex/commit/cd8831bdda317472c2e52bc66d8349e20bdfb2ed))
* **server:** confined run_command and the Shell agent for users with a shell ([#1821](https://github.com/tmac1973/haruspex/issues/1821)) ([bb95a5d](https://github.com/tmac1973/haruspex/commit/bb95a5d4177dc30dbacb7aa753c2d2d91493480e))
* **server:** each user has a database file and folders of their own ([#1814](https://github.com/tmac1973/haruspex/issues/1814)) ([9fca8c3](https://github.com/tmac1973/haruspex/commit/9fca8c38c23b6d44a193d3643d3bd012363fb67b))
* **server:** each user has settings of their own ([#1817](https://github.com/tmac1973/haruspex/issues/1817)) ([c7f8723](https://github.com/tmac1973/haruspex/commit/c7f8723d881fe3c97f75349f6bcd903b465b6fab))
* **server:** each user's devices get only their own events, prompts and files ([#1816](https://github.com/tmac1973/haruspex/issues/1816)) ([359fbcc](https://github.com/tmac1973/haruspex/commit/359fbccad0329a887743e660b0048a476614bb0c))
* **server:** each user's email and calendar accounts and passwords are their own ([#1818](https://github.com/tmac1973/haruspex/issues/1818)) ([00a6ad7](https://github.com/tmac1973/haruspex/commit/00a6ad739bdd9219d562481c5d5e87d47a41c842))
* **server:** email job notices to the admin, batched and capped per hour ([#1862](https://github.com/tmac1973/haruspex/issues/1862)) ([01e6b25](https://github.com/tmac1973/haruspex/commit/01e6b25815bd6ddb612e08ba7d490e3111bc067d))
* **server:** export a user and import them on another server ([#1836](https://github.com/tmac1973/haruspex/issues/1836)) ([1fdbf2a](https://github.com/tmac1973/haruspex/commit/1fdbf2acc4b936b78af2b06f9faa7d45fc16cce4))
* **server:** give a watched background command its notice turn with no window ([#1846](https://github.com/tmac1973/haruspex/issues/1846)) ([dfd0085](https://github.com/tmac1973/haruspex/commit/dfd00856fe2b91e61cd782ab0f593ea5683ccf43))
* **server:** hand core the job media, mcp, memory, notebook and notice hosts ([#1736](https://github.com/tmac1973/haruspex/issues/1736)) ([51867f2](https://github.com/tmac1973/haruspex/commit/51867f23667965b54d7c3a596ad51e32d17555cc))
* **server:** hold each user who isn't an admin to their own folders ([#1819](https://github.com/tmac1973/haruspex/issues/1819)) ([3604f28](https://github.com/tmac1973/haruspex/commit/3604f28fba66a2d69ea24c6e9006af1428524f16))
* **server:** install and auto-start mcp servers on the server ([#1737](https://github.com/tmac1973/haruspex/issues/1737)) ([bf41cca](https://github.com/tmac1973/haruspex/commit/bf41cca4a9062a869c61d894c1035fce69c1dd63))
* **server:** keep an audit log of who did what, and from where ([#1845](https://github.com/tmac1973/haruspex/issues/1845)) ([ab17cf5](https://github.com/tmac1973/haruspex/commit/ab17cf52ebf1b267c12277c5c91f48c5089244b5))
* **server:** let a device with Settings administer a server with no window ([#1785](https://github.com/tmac1973/haruspex/issues/1785)) ([222339f](https://github.com/tmac1973/haruspex/commit/222339fddf1f86dc9891ca1fc9f839737b37ccfe))
* **server:** manage guest chat links from an administrator's browser ([#1852](https://github.com/tmac1973/haruspex/issues/1852)) ([addab4a](https://github.com/tmac1973/haruspex/commit/addab4acb71b15da85316e50d67b23fa3df853e4))
* **server:** manage mcp servers from a browser ([#1758](https://github.com/tmac1973/haruspex/issues/1758)) ([e2dafb9](https://github.com/tmac1973/haruspex/commit/e2dafb93010601f769ce09ea3c545fd842efe69f))
* **server:** one run at a time is each user's, and removing a user stops their work ([#1830](https://github.com/tmac1973/haruspex/issues/1830)) ([822ffde](https://github.com/tmac1973/haruspex/commit/822ffde959b53575375d368872cd776eef77b0ac))
* **server:** open settings → integrations and mcp servers to users who aren't admins ([#1865](https://github.com/tmac1973/haruspex/issues/1865)) ([3f27f2e](https://github.com/tmac1973/haruspex/commit/3f27f2e687eb9a177a87a0066c6c87eca9b0eae9))
* **server:** people who aren't admins add remote MCP servers of their own ([#1825](https://github.com/tmac1973/haruspex/issues/1825)) ([ef333b7](https://github.com/tmac1973/haruspex/commit/ef333b7850bda11a248b78b4a3045d60931dcaed))
* **server:** people who aren't admins sign in to their own MCP servers ([#1827](https://github.com/tmac1973/haruspex/issues/1827)) ([3ada443](https://github.com/tmac1973/haruspex/commit/3ada44391d39390c8df86ad14b10b7eba298f2c2))
* **server:** people who aren't admins use only the MCP servers an admin shared ([#1824](https://github.com/tmac1973/haruspex/issues/1824)) ([3653dc6](https://github.com/tmac1973/haruspex/commit/3653dc6a28fa5583edd3b89b5aab12de8b5f7961))
* **server:** push-to-talk from a browser, recorded on the device and transcribed on the server ([#1907](https://github.com/tmac1973/haruspex/issues/1907)) ([697d14a](https://github.com/tmac1973/haruspex/commit/697d14ac254dc94594714e9b9886098a61fba102))
* **server:** python lint and the notebook link check with no window ([#1856](https://github.com/tmac1973/haruspex/issues/1856)) ([8b5697e](https://github.com/tmac1973/haruspex/commit/8b5697e93efa7543d4ecc84aed47d4d08aa9b43f))
* **server:** removing a user can delete their data too ([#1835](https://github.com/tmac1973/haruspex/issues/1835)) ([0e7c114](https://github.com/tmac1973/haruspex/commit/0e7c114f34fd5a547347f28a43192fcd83638740))
* **server:** research by email's inbox watchers on the server ([#1746](https://github.com/tmac1973/haruspex/issues/1746)) ([7f0d59d](https://github.com/tmac1973/haruspex/commit/7f0d59d2f5604332a021c02777c33b53d68a8837))
* **server:** run auto-fix turns for a code session's pr with no window ([#1851](https://github.com/tmac1973/haruspex/issues/1851)) ([85657fb](https://github.com/tmac1973/haruspex/commit/85657fbea061b80fe1cb99ccb9c2f4408042ee7d))
* **server:** run background tasks' notice turns in core ([#1853](https://github.com/tmac1973/haruspex/issues/1853)) ([4a70279](https://github.com/tmac1973/haruspex/commit/4a70279491c2e4c844dc33a88a806473f1db2f28))
* **server:** run python in the operating-system sandbox, as the app does ([#1729](https://github.com/tmac1973/haruspex/issues/1729)) ([7f80e9a](https://github.com/tmac1973/haruspex/commit/7f80e9a17de1669219906f4c4e61284ee866f89f))
* **server:** run_command and code's background processes on the server ([#1731](https://github.com/tmac1973/haruspex/issues/1731)) ([dda1d51](https://github.com/tmac1973/haruspex/commit/dda1d51d6daf2086ce0b3499d7eba493896d6f95))
* **server:** seed the shipped skills on the server ([#1739](https://github.com/tmac1973/haruspex/issues/1739)) ([21b7937](https://github.com/tmac1973/haruspex/commit/21b7937fbe40e4978de154df2e744c8bb497d6d3))
* **server:** serve Code's web preview to a browser, sandboxed on the server's own origin ([#1857](https://github.com/tmac1973/haruspex/issues/1857)) ([38c2bcc](https://github.com/tmac1973/haruspex/commit/38c2bcc208a43437fdcce44db5f07fbfc7b173a3))
* **server:** serve your own certificate, and trust a reverse proxy's X-Forwarded-For ([#1840](https://github.com/tmac1973/haruspex/issues/1840)) ([0fabcb1](https://github.com/tmac1973/haruspex/commit/0fabcb13bb4d2ebb921ece13be5281cae1bbd691))
* **server:** settings → integrations from an administrator's browser ([#1859](https://github.com/tmac1973/haruspex/issues/1859)) ([75fc6bb](https://github.com/tmac1973/haruspex/commit/75fc6bba4789c11eadba24649c767a64b9af478d))
* **server:** settings → skills and cameras from an administrator's browser ([#1854](https://github.com/tmac1973/haruspex/issues/1854)) ([5ac976c](https://github.com/tmac1973/haruspex/commit/5ac976c9622acaaa38e362538b511a67d2f3549a))
* **server:** settings → users, and each event carries its user ([#1802](https://github.com/tmac1973/haruspex/issues/1802)) ([32adba3](https://github.com/tmac1973/haruspex/commit/32adba3c3b3cd6b19b8f8898b27de0e9c296ad54))
* **server:** show a device's pairing link again while it still works ([#1904](https://github.com/tmac1973/haruspex/issues/1904)) ([3b62020](https://github.com/tmac1973/haruspex/commit/3b62020d63a527afb75768c150c5b76dc9e794a6))
* **server:** the cameras' watchers on the server ([#1747](https://github.com/tmac1973/haruspex/issues/1747)) ([60c0956](https://github.com/tmac1973/haruspex/commit/60c0956d3e93462aac1cb816798baab08a8aa359))
* **server:** the host tools on the server ([#1735](https://github.com/tmac1973/haruspex/issues/1735)) ([055db75](https://github.com/tmac1973/haruspex/commit/055db75c0f74391973bc27223fbeb2e37f58977a))
* **server:** the model's slots are shared fairly between users ([#1832](https://github.com/tmac1973/haruspex/issues/1832)) ([e6a6517](https://github.com/tmac1973/haruspex/commit/e6a6517bd03526b82f91f23cbd01c254a80504e8))
* **server:** the pr watcher on the server ([#1749](https://github.com/tmac1973/haruspex/issues/1749)) ([5527358](https://github.com/tmac1973/haruspex/commit/55273589e20147f8bc62288d25e4d01ee5536412))
* **server:** the shell tab's live terminal on the server ([#1745](https://github.com/tmac1973/haruspex/issues/1745)) ([01924bb](https://github.com/tmac1973/haruspex/commit/01924bb054efcaf8b90f8c4ad14926a87592fe8f))
* **server:** users who sign in with a name and password ([#1798](https://github.com/tmac1973/haruspex/issues/1798)) ([e7a3c9b](https://github.com/tmac1973/haruspex/commit/e7a3c9bcc0e1cecfabe3097530f9de9f6f1c10ba))
* settings → image generation's bundled engine works from a browser, through the host ([#1659](https://github.com/tmac1973/haruspex/issues/1659)) ([88d17da](https://github.com/tmac1973/haruspex/commit/88d17da4fa8d9b204c3ea02f55a83fef434c90cc))
* settings → inference's local models and server work from a browser, through the host ([#1658](https://github.com/tmac1973/haruspex/issues/1658)) ([e3e252b](https://github.com/tmac1973/haruspex/commit/e3e252be4e8299a882a8ab94039ba78c0a179c2e))
* **settings:** phase 03 — unify settings into versioned SQLite with 0.2.x migration and split settings.ts ([#1525](https://github.com/tmac1973/haruspex/issues/1525)) ([47bcd4c](https://github.com/tmac1973/haruspex/commit/47bcd4cab435859e906a943f449322f0667598b0))
* **site:** link the next release's guide from the home page ([#1565](https://github.com/tmac1973/haruspex/issues/1565)) ([476bb77](https://github.com/tmac1973/haruspex/commit/476bb775cbdde57b02e9ea0efc009382001a72f7))
* **site:** publish the released guide at /guide/ and main's at /next/guide/ ([#1563](https://github.com/tmac1973/haruspex/issues/1563)) ([531f165](https://github.com/tmac1973/haruspex/commit/531f165a4aa5f28f050550b2ca149ecf307d959d))
* switch tray close to destroy WebView, remove Chromium throttling flags, and finalize 0.3.0 docs ([#1535](https://github.com/tmac1973/haruspex/issues/1535)) ([7e43a2f](https://github.com/tmac1973/haruspex/commit/7e43a2f65f0c914a3fc00abaf7a4659d4f6deebc))
* **tasks:** give the desktop's task notice turns in core too ([#1860](https://github.com/tmac1973/haruspex/issues/1860)) ([fdc2395](https://github.com/tmac1973/haruspex/commit/fdc2395f0b18b177e911e521c017636979784729))
* test generations and comfyui model installs work from a browser, through the host ([#1663](https://github.com/tmac1973/haruspex/issues/1663)) ([e57d9cf](https://github.com/tmac1973/haruspex/commit/e57d9cf914fc804e784b2a52e144c0a6a2e72ff7))
* the 3D models job judges in the main window while it is open ([#1643](https://github.com/tmac1973/haruspex/issues/1643)) ([3f19c1f](https://github.com/tmac1973/haruspex/commit/3f19c1f91c6accd418e721cfeb2910780b44476b))
* the window follows settings another device changes ([#1648](https://github.com/tmac1973/haruspex/issues/1648)) ([8dafb13](https://github.com/tmac1973/haruspex/commit/8dafb1395d7150d773f4fa531a9c12b1465d3bd5))
* **web-peers:** unify Owner and Guest on src/web/ over haruspex-core HTTP/SSE and direct peer routing ([#1534](https://github.com/tmac1973/haruspex/issues/1534)) ([6ff1b87](https://github.com/tmac1973/haruspex/commit/6ff1b87425a4bc9579b40ef033077619201fcc52))
* **web:** folder pickers browse this computer's folders in a browser ([#1621](https://github.com/tmac1973/haruspex/issues/1621)) ([7daad9a](https://github.com/tmac1973/haruspex/commit/7daad9a8653ab529e8d2680788902d6f30b415f0))
* **web:** hide the pickers a browser can't use ([#1625](https://github.com/tmac1973/haruspex/issues/1625)) ([351d139](https://github.com/tmac1973/haruspex/commit/351d1395c9aeaa097ce36469578a91cff12de946))
* **web:** listen on the guest chat page ([#1636](https://github.com/tmac1973/haruspex/issues/1636)) ([bf408d3](https://github.com/tmac1973/haruspex/commit/bf408d3009c3c676b9ab244132f6edf3eb7c7516))
* **web:** memory, semantic search and model feedback work in a browser ([#1628](https://github.com/tmac1973/haruspex/issues/1628)) ([09c8465](https://github.com/tmac1973/haruspex/commit/09c846594063a3354444d710814d219418cb3494))
* **web:** notebook files and imports upload from a browser ([#1624](https://github.com/tmac1973/haruspex/issues/1624)) ([7361425](https://github.com/tmac1973/haruspex/commit/7361425f5e7fc6748bbe1d5a093e93040f01e3b4))
* **web:** probes and model lists use saved keys from a browser ([#1630](https://github.com/tmac1973/haruspex/issues/1630)) ([fb18fda](https://github.com/tmac1973/haruspex/commit/fb18fda30594c0313b294f176b3adc57044d3808))
* **web:** Save As and exports download in a browser ([#1622](https://github.com/tmac1973/haruspex/issues/1622)) ([d55d9c7](https://github.com/tmac1973/haruspex/commit/d55d9c70b7a8729381af4fa4f6fc9e01d06bc679))
* **web:** the guest chat page grows up ([#1635](https://github.com/tmac1973/haruspex/issues/1635)) ([38e4ebe](https://github.com/tmac1973/haruspex/commit/38e4ebe4b0fa0e51a284e02a8f619b5e4f114468))
* **web:** voices, notebook backups and diagnostics work in a browser ([#1626](https://github.com/tmac1973/haruspex/issues/1626)) ([6d057a2](https://github.com/tmac1973/haruspex/commit/6d057a250f49745d64cdca5f5740ea034aa2b5bd))


### Bug Fixes

* **agent:** ask for more sources in the search result, not after the answer ([#1890](https://github.com/tmac1973/haruspex/issues/1890)) ([cea6383](https://github.com/tmac1973/haruspex/commit/cea638394e5d9faefde36bfb23dd75c2b3954aba))
* **audio:** name each audio device once in Settings → Audio ([#1741](https://github.com/tmac1973/haruspex/issues/1741)) ([b414896](https://github.com/tmac1973/haruspex/commit/b414896df67ca809d303a759cd2a6c44c220def2))
* **auth:** constant-time pairing and media tokens, private temp files, absolute server paths ([#1876](https://github.com/tmac1973/haruspex/issues/1876)) ([6372def](https://github.com/tmac1973/haruspex/commit/6372def0b8c85a93202c1758547fc0c5ff7ed5a0))
* **calendar:** check a new account before it is switched on ([#1868](https://github.com/tmac1973/haruspex/issues/1868)) ([8262689](https://github.com/tmac1973/haruspex/commit/8262689a2f84630fa96c2b698c217d4d3af0ecb1))
* **chat:** allow fetched hero images in phantom-image check and label nudge retries ([#1521](https://github.com/tmac1973/haruspex/issues/1521)) ([03b097c](https://github.com/tmac1973/haruspex/commit/03b097cdaea0ac8429e87abf353ea34e741de7e5))
* **chat:** an answer core stopped shows why, with Continue, and holds the chat's notices ([#1599](https://github.com/tmac1973/haruspex/issues/1599)) ([6d23627](https://github.com/tmac1973/haruspex/commit/6d236277dd5c9b95016ac437d5b98fcc71d81ef4))
* **chat:** end a turn whose end the event bus dropped, and fail an empty answer ([#1609](https://github.com/tmac1973/haruspex/issues/1609)) ([6ebf311](https://github.com/tmac1973/haruspex/commit/6ebf311d7f0b4c1984c761d5d4204b6c8b43404d))
* **chat:** give a chat made elsewhere its own folder in this client ([#1750](https://github.com/tmac1973/haruspex/issues/1750)) ([99fe40f](https://github.com/tmac1973/haruspex/commit/99fe40f04cdaf0d0e624f2a3926deda2ee362a94))
* **chat:** keep a running turn's conversation when the list refreshes ([#1566](https://github.com/tmac1973/haruspex/issues/1566)) ([72c7aae](https://github.com/tmac1973/haruspex/commit/72c7aae5c6b4287141af848854594de050cf9232))
* **chat:** keep chats' folders right when made or changed from a browser ([#1742](https://github.com/tmac1973/haruspex/issues/1742)) ([1046b6f](https://github.com/tmac1973/haruspex/commit/1046b6f984a6eaea9e73c166f40a1f493a25ba58))
* **chat:** name the packages on an install_package step that lists them ([#1769](https://github.com/tmac1973/haruspex/issues/1769)) ([9329036](https://github.com/tmac1973/haruspex/commit/9329036db2aed4296a4e875a3fb4d0fb9a6a75f3))
* **chat:** send a browser chat's generated pictures as a list, not a Result ([#1757](https://github.com/tmac1973/haruspex/issues/1757)) ([8c2e75b](https://github.com/tmac1973/haruspex/commit/8c2e75be9ac2ca9fa696e02a469482098b241dfb))
* **chat:** show a background task's card in a browser when the window ran the tool ([#1764](https://github.com/tmac1973/haruspex/issues/1764)) ([c932e9a](https://github.com/tmac1973/haruspex/commit/c932e9a49fff84fe23587959e7ff6e6a7d930eae))
* **chat:** show a generated picture in a browser chat ([#1755](https://github.com/tmac1973/haruspex/issues/1755)) ([068a2ab](https://github.com/tmac1973/haruspex/commit/068a2ab8de06fa859cd092e4594c009e3a60541b))
* **chat:** show a turn another client ran in the open chat ([#1744](https://github.com/tmac1973/haruspex/issues/1744)) ([0a69970](https://github.com/tmac1973/haruspex/commit/0a699703f177c9ac8ee285473a1f4a7d39574de7))
* **chat:** show only the model call in flight, as the window's loop did ([#1548](https://github.com/tmac1973/haruspex/issues/1548)) ([72e7c9d](https://github.com/tmac1973/haruspex/commit/72e7c9d103c43062f455e84b3a99d50e2e000516))
* **chat:** stop calling the app's own clip and song links made up on windows ([#1768](https://github.com/tmac1973/haruspex/issues/1768)) ([dac87c2](https://github.com/tmac1973/haruspex/commit/dac87c2ee479e0f08a2f963acd3c34791bfa1f50))
* **code:** close the core-turn gaps part three found ([#1608](https://github.com/tmac1973/haruspex/issues/1608)) ([87eb036](https://github.com/tmac1973/haruspex/commit/87eb036017c7d70f1c4a17c857ed799c2bf0c35b))
* **code:** count the .glb check_3d writes by default as a write ([#1775](https://github.com/tmac1973/haruspex/issues/1775)) ([f2d1243](https://github.com/tmac1973/haruspex/commit/f2d1243245f6c2e093f72e1d912808fc38b7c8c8))
* **code:** follow-ups from the [#1728](https://github.com/tmac1973/haruspex/issues/1728) live pass ([#1839](https://github.com/tmac1973/haruspex/issues/1839)) ([7b6a4c6](https://github.com/tmac1973/haruspex/commit/7b6a4c6192e254205e24deda3c1a2b59a6ba8de5)), closes [#1790](https://github.com/tmac1973/haruspex/issues/1790)
* **code:** keep the agent to what the user asked ([#1519](https://github.com/tmac1973/haruspex/issues/1519)) ([b72d18e](https://github.com/tmac1973/haruspex/commit/b72d18e17fe9c456dd57771e22378f7181d8ef27))
* **code:** let a read subtask on windows run powershell's read cmdlets ([#1766](https://github.com/tmac1973/haruspex/issues/1766)) ([fcb7986](https://github.com/tmac1973/haruspex/commit/fcb7986cce9d169080ebd750e84730bd5494183d))
* **code:** place each round's text and reasoning with its steps, and host MCP tools in the window ([#1546](https://github.com/tmac1973/haruspex/issues/1546)) ([c88180c](https://github.com/tmac1973/haruspex/commit/c88180c15886a3ed4d9376f6572f1b332216cb14))
* **code:** run PowerShell commands from a script file, not -EncodedCommand ([#1616](https://github.com/tmac1973/haruspex/issues/1616)) ([c6ae51f](https://github.com/tmac1973/haruspex/commit/c6ae51f15049e699292bc08b8d79fbe044948747))
* **code:** save a closed session's background subtask cards as stopped ([#1779](https://github.com/tmac1973/haruspex/issues/1779)) ([cf0f9f2](https://github.com/tmac1973/haruspex/commit/cf0f9f2f60b799d189c267dc27bcbbaee6bbdc7d))
* **code:** show a subtask's whole report on its card, and offer no recall where none is kept ([#1777](https://github.com/tmac1973/haruspex/issues/1777)) ([3a5b58e](https://github.com/tmac1973/haruspex/commit/3a5b58e61c97ae7987e88d0500a98efd9090f82f))
* **code:** show Stop on a background subtask's card after its turn ends ([#1778](https://github.com/tmac1973/haruspex/issues/1778)) ([e96a02e](https://github.com/tmac1973/haruspex/commit/e96a02e2dc61147796956f532618b81bb89627f0))
* **code:** tell PowerShell sessions how to write their commands ([#1611](https://github.com/tmac1973/haruspex/issues/1611)) ([988c5f2](https://github.com/tmac1973/haruspex/commit/988c5f21a8923630ed73d28015f478db262a4e96))
* **code:** tell the agent the user stopped a subtask that it waited for ([#1776](https://github.com/tmac1973/haruspex/issues/1776)) ([4e3a8a9](https://github.com/tmac1973/haruspex/commit/4e3a8a9baa0bdfce79db548572cc2588d844bfcf))
* **code:** tell the agent when a 3D delegate stopped at its round or cost limit ([#1780](https://github.com/tmac1973/haruspex/issues/1780)) ([5e1cfe1](https://github.com/tmac1973/haruspex/commit/5e1cfe11182d3a2578a5e5378758fa0957bdba09))
* **code:** typing no longer lags in a long session ([#1612](https://github.com/tmac1973/haruspex/issues/1612)) ([974df65](https://github.com/tmac1973/haruspex/commit/974df655584582f1459e92875d9cf5d511ba947b))
* **core:** a browser chat attaches pictures larger than 64 KB ([#1730](https://github.com/tmac1973/haruspex/issues/1730)) ([888b1da](https://github.com/tmac1973/haruspex/commit/888b1da60ab2b57c595e4564b4f1b0ecffca6c66))
* **core:** a browser turn's attachments reach tools the window runs ([#1734](https://github.com/tmac1973/haruspex/issues/1734)) ([90c2b9e](https://github.com/tmac1973/haruspex/commit/90c2b9ef52c8740a5108c0d2da1adb4e894935a2))
* **core:** a browser's notebook search finds by meaning when it asks ([#1666](https://github.com/tmac1973/haruspex/issues/1666)) ([b0775d7](https://github.com/tmac1973/haruspex/commit/b0775d73d6a11ef0e9211762ce048e97ce7a6a15))
* **core:** a refused delete or move names the run or session, not "this conversation" ([#1642](https://github.com/tmac1973/haruspex/issues/1642)) ([4eaeb3f](https://github.com/tmac1973/haruspex/commit/4eaeb3fe9a705d0a53f4993f489d57eff539e8e8))
* **core:** a sprite's key-coloured pixels count on its own palette ([#1686](https://github.com/tmac1973/haruspex/issues/1686)) ([f148cad](https://github.com/tmac1973/haruspex/commit/f148cad61fb59b3b194ebbbdb16e297ccbc4b3b3))
* **core:** a subtask's events are its own, so it never ends its parent's turn ([#1688](https://github.com/tmac1973/haruspex/issues/1688)) ([fc2f3f8](https://github.com/tmac1973/haruspex/commit/fc2f3f8326fa7847a9d22cef60bb4482286fbfe5))
* **core:** a trusted owner who opens the guest link stays the owner ([#1638](https://github.com/tmac1973/haruspex/issues/1638)) ([0bfaaf4](https://github.com/tmac1973/haruspex/commit/0bfaaf4355c539f438621ac3ea028d3e0c5c773a))
* **core:** a turn no window started offers only the mcp tools settings switch on ([#1645](https://github.com/tmac1973/haruspex/issues/1645)) ([54c1a26](https://github.com/tmac1973/haruspex/commit/54c1a26996301e31c939c7bfe3165a903805c468))
* **core:** check the speech and music servers' key pairings from a browser ([#1629](https://github.com/tmac1973/haruspex/issues/1629)) ([ceacc02](https://github.com/tmac1973/haruspex/commit/ceacc0284a341091c02381aefdad9c2500be5c79))
* **core:** check_3d follows a code session's own helpers ([#1684](https://github.com/tmac1973/haruspex/issues/1684)) ([7a3f311](https://github.com/tmac1973/haruspex/commit/7a3f311f10bc11fdcf7221d685941bda44d9388b))
* **core:** free an inference slot however its call ends, and reap orphaned search browsers ([#1614](https://github.com/tmac1973/haruspex/issues/1614)) ([f6c6761](https://github.com/tmac1973/haruspex/commit/f6c676111a452766dfdc3e05849c0219dbaa6211))
* **core:** honour each tab's step limit, and close five cutover items ([#1547](https://github.com/tmac1973/haruspex/issues/1547)) ([f3b1d67](https://github.com/tmac1973/haruspex/commit/f3b1d67d376fb75d1137a494af4047f2a811c19f))
* **core:** memory count follows core's saves, recall shows while streaming, draft reply Stop ends its turn ([#1602](https://github.com/tmac1973/haruspex/issues/1602)) ([5a5cb7c](https://github.com/tmac1973/haruspex/commit/5a5cb7c25c8a9e216bf453f8188ea7ec29f36581))
* **core:** record the files a job run, chat or Code turn writes, and tidy only those ([#1641](https://github.com/tmac1973/haruspex/issues/1641)) ([c8dd83e](https://github.com/tmac1973/haruspex/commit/c8dd83e5aeb37f1252f75153f38ec3b50f82ce5c))
* **core:** send tool pictures to a model that can see them ([#1556](https://github.com/tmac1973/haruspex/issues/1556)) ([a00f017](https://github.com/tmac1973/haruspex/commit/a00f0177c344889b91d51e8cfb8ac41bff026e9d))
* **core:** show a slow tool's progress on its step in core turns ([#1781](https://github.com/tmac1973/haruspex/issues/1781)) ([9d8688f](https://github.com/tmac1973/haruspex/commit/9d8688ff81de6f572dcc508ee095854580137bf4))
* **email:** start inbox watchers on the runtime, not the main thread ([#1748](https://github.com/tmac1973/haruspex/issues/1748)) ([744ddae](https://github.com/tmac1973/haruspex/commit/744ddae9ce2ac1fb00a39ab91418ed54f5f757d1))
* **engine:** name the job run or code session a core question comes from ([#1894](https://github.com/tmac1973/haruspex/issues/1894)) ([6cbe83c](https://github.com/tmac1973/haruspex/commit/6cbe83c799f3d8cc0ac23eea567640c47183b9dc)), closes [#1892](https://github.com/tmac1973/haruspex/issues/1892)
* **files:** write spreadsheet formulas as formulas ([#1733](https://github.com/tmac1973/haruspex/issues/1733)) ([28109ed](https://github.com/tmac1973/haruspex/commit/28109ed652d1ce6997908641174b646a7018892e))
* **github-requests:** run a fix's checks in powershell on windows ([#1871](https://github.com/tmac1973/haruspex/issues/1871)) ([a6d6799](https://github.com/tmac1973/haruspex/commit/a6d67992691335f25f9036f3a35bc582cbbfa4a6))
* **image:** edit the window around an area on Lemonade, not the whole picture with a mask ([#1783](https://github.com/tmac1973/haruspex/issues/1783)) ([03801dc](https://github.com/tmac1973/haruspex/commit/03801dc1be76897d30136379ec4b6a5f4bc8432d))
* **image:** say why the bundled engine didn't start, and ask before deleting its models ([#1788](https://github.com/tmac1973/haruspex/issues/1788)) ([61d35ca](https://github.com/tmac1973/haruspex/commit/61d35ca3860f94ec4e6b843969e1515588f41d14))
* **images:** refuse an image model nobody has before a background task starts, and take the server's model name ([#1767](https://github.com/tmac1973/haruspex/issues/1767)) ([e8f4f65](https://github.com/tmac1973/haruspex/commit/e8f4f658b45108d4a832e92abbba412b64a8fcc6))
* **inference:** keep multi-byte characters split across stream chunks ([#1872](https://github.com/tmac1973/haruspex/issues/1872)) ([44c1fe3](https://github.com/tmac1973/haruspex/commit/44c1fe351a0dc3ed81d7222941605946839d9cff))
* **inference:** probe detects a server with chat completions and no model list ([#1657](https://github.com/tmac1973/haruspex/issues/1657)) ([03bf008](https://github.com/tmac1973/haruspex/commit/03bf00841a56d305bf72842d79397818e7e42d47))
* **inference:** send llama-server's key on core's turns to the Local backend ([#1797](https://github.com/tmac1973/haruspex/issues/1797)) ([f31a8ba](https://github.com/tmac1973/haruspex/commit/f31a8ba84d12ff1cd4c6a897984dc3b63052528d))
* **jobs:** github requests polls its repositories every 5 minutes again ([#1867](https://github.com/tmac1973/haruspex/issues/1867)) ([aef46e3](https://github.com/tmac1973/haruspex/commit/aef46e32b447a1d7812363f3add6cd62a5ea3370)), closes [#1589](https://github.com/tmac1973/haruspex/issues/1589)
* **jobs:** keep a GitHub fix's pull request to the fix ([#1560](https://github.com/tmac1973/haruspex/issues/1560)) ([a91b1ad](https://github.com/tmac1973/haruspex/commit/a91b1ad1c31450acd4f309b1419bbb7c3d4660d1))
* **jobs:** the run view shows the text a core job turn streams ([#1685](https://github.com/tmac1973/haruspex/issues/1685)) ([c517cc7](https://github.com/tmac1973/haruspex/commit/c517cc71ad1b10d29ca90c385d67946525fcc1a7))
* **mcp:** auto-start skips a server whose setup isn't finished ([#1647](https://github.com/tmac1973/haruspex/issues/1647)) ([7b4ebe9](https://github.com/tmac1973/haruspex/commit/7b4ebe92940bd914bd1f77d6d9fc86804e4f9e42))
* **mcp:** install blender's add-on for the newest blender, not an old copy ([#1813](https://github.com/tmac1973/haruspex/issues/1813)) ([dc40476](https://github.com/tmac1973/haruspex/commit/dc4047630ea4fb6da10ea23811c20ce22cd1b626))
* **mcp:** read a companion probe's error result as disconnected ([#1794](https://github.com/tmac1973/haruspex/issues/1794)) ([44801da](https://github.com/tmac1973/haruspex/commit/44801dace1b1157bf5747b7d10567f07ab05713b))
* **mcp:** save a file Playwright names into the turn's folder ([#1553](https://github.com/tmac1973/haruspex/issues/1553)) ([8d6480c](https://github.com/tmac1973/haruspex/commit/8d6480ccc795b9a18cc591ad4656b66d680e92ec))
* **models:** follow comfy-org's renamed wan repos in the video catalogue ([#1866](https://github.com/tmac1973/haruspex/issues/1866)) ([6c0add1](https://github.com/tmac1973/haruspex/commit/6c0add14a5f3044c69ca2f6a0d81cce7c0cc90b7)), closes [#1692](https://github.com/tmac1973/haruspex/issues/1692)
* **models:** pin catalog downloads to a hugging face revision ([#1653](https://github.com/tmac1973/haruspex/issues/1653)) ([ae80192](https://github.com/tmac1973/haruspex/commit/ae801929313a0f2993e55891a495ce278ceda5e9)), closes [#1649](https://github.com/tmac1973/haruspex/issues/1649)
* **models:** pin image and whisper downloads to a hugging face revision ([#1674](https://github.com/tmac1973/haruspex/issues/1674)) ([6ce51b9](https://github.com/tmac1973/haruspex/commit/6ce51b98c37a1acb5816fef2a42926e1c0b7f421)), closes [#1654](https://github.com/tmac1973/haruspex/issues/1654)
* **music:** send ace-server a WAV of a FLAC or OGG song ([#1732](https://github.com/tmac1973/haruspex/issues/1732)) ([ba9a6b0](https://github.com/tmac1973/haruspex/commit/ba9a6b0d4e1b1789c3181440617b6c5792ccd926))
* **notebooks:** a notebook chat turn in core knows its notebook, works in its folder and keeps to its step limit ([#1596](https://github.com/tmac1973/haruspex/issues/1596)) ([af44906](https://github.com/tmac1973/haruspex/commit/af449066bc7103d682ed5e59bf0a0a5eda067d73))
* **python:** run in a notebook's scratch folder inside the app's data ([#1884](https://github.com/tmac1973/haruspex/issues/1884)) ([16da703](https://github.com/tmac1973/haruspex/commit/16da70380f2e6bd56727d4a55366288d4d25193e)), closes [#1883](https://github.com/tmac1973/haruspex/issues/1883)
* **remote:** answer the window's own questions in a browser ([#1759](https://github.com/tmac1973/haruspex/issues/1759)) ([52d1eb6](https://github.com/tmac1973/haruspex/commit/52d1eb66c18e3030c82b6ffd50af1ad8e9ad3a5b))
* **remote:** count only a wrong token toward the sign-in lockout ([#1786](https://github.com/tmac1973/haruspex/issues/1786)) ([463e26e](https://github.com/tmac1973/haruspex/commit/463e26e55d1e259c1f5b1dbedc975a0031700cb6))
* **remote:** let a page signed in through core reach the window's prompts ([#1784](https://github.com/tmac1973/haruspex/issues/1784)) ([af1efc7](https://github.com/tmac1973/haruspex/commit/af1efc7ad57873b0362451f5d718137e667f9788))
* **remote:** show settings read-only to a device without the settings scope ([#1789](https://github.com/tmac1973/haruspex/issues/1789)) ([808407f](https://github.com/tmac1973/haruspex/commit/808407fd84596649ff63efe7bd8d44db3c9d951d))
* **sandbox:** build rust and run node in the windows sandbox, and keep protected folders protected ([#1762](https://github.com/tmac1973/haruspex/issues/1762)) ([eb9d8a6](https://github.com/tmac1973/haruspex/commit/eb9d8a6f2ed82037b04fcde50c277b8eaf88a48f))
* **sandbox:** build the confine argument helpers on linux only ([#1881](https://github.com/tmac1973/haruspex/issues/1881)) ([0f4ade7](https://github.com/tmac1973/haruspex/commit/0f4ade74c5e5786c3c1c09b2433b04a40f55a263))
* **sandbox:** check the Linux sandbox across distros, and fix what they found ([#1551](https://github.com/tmac1973/haruspex/issues/1551)) ([e866ae4](https://github.com/tmac1973/haruspex/commit/e866ae4253a44b35de9136949d6aebd7a8a512e2))
* **sandbox:** give back Windows Python grants no session uses, and refuse FAT and network folders ([#1554](https://github.com/tmac1973/haruspex/issues/1554)) ([dd058e3](https://github.com/tmac1973/haruspex/commit/dd058e30b6e1b0cfa67d1ee2d4ec9ca4f8a1831a))
* **sandbox:** keep macOS Python off this computer's services, and test it on macOS ([#1550](https://github.com/tmac1973/haruspex/issues/1550)) ([ba962e2](https://github.com/tmac1973/haruspex/commit/ba962e2e2d53cdd803933c4426165cad61f9da8c))
* **sandbox:** let a coding job commit in a worktree on windows, and fail on a phase commit git refuses ([#1885](https://github.com/tmac1973/haruspex/issues/1885)) ([6f6d55b](https://github.com/tmac1973/haruspex/commit/6f6d55bfddb2be8329985d9a4c928489929bebbf))
* **sandbox:** let a windows sandboxed command use its folder and keep cargo credentials out ([#1761](https://github.com/tmac1973/haruspex/issues/1761)) ([0c7323a](https://github.com/tmac1973/haruspex/commit/0c7323a6345c2b9cd159cd0f6d8fe460af11e314))
* **sandbox:** name the failed step and the container options when python's sandbox can't start ([#1849](https://github.com/tmac1973/haruspex/issues/1849)) ([125bb41](https://github.com/tmac1973/haruspex/commit/125bb41c2505e7a321f57c7659f08fc9cc665f3a))
* **sandbox:** stop node's piped child spawns on windows at once instead of spinning ([#1810](https://github.com/tmac1973/haruspex/issues/1810)) ([cb20abd](https://github.com/tmac1973/haruspex/commit/cb20abde01911c2d9ad0ae39a1ff797dd8645d8a))
* **scripts:** two release-test harness fixes: media-smoke and mac smoke ([#1893](https://github.com/tmac1973/haruspex/issues/1893)) ([91c6a97](https://github.com/tmac1973/haruspex/commit/91c6a973cba79074d45f52589e629f3a0fa681e3))
* **search:** read a browser's version from its file on windows instead of starting it ([#1805](https://github.com/tmac1973/haruspex/issues/1805)) ([3db8368](https://github.com/tmac1973/haruspex/commit/3db836863adcfaec94ad7872ca45eb204d3a8013))
* **search:** run browser searches side by side and stop waiting on empty pages ([#1582](https://github.com/tmac1973/haruspex/issues/1582)) ([d752ca3](https://github.com/tmac1973/haruspex/commit/d752ca364d625186f121411b5108494aa2e66acb))
* **search:** say when the browser path didn't work and another browser was used ([#1792](https://github.com/tmac1973/haruspex/issues/1792)) ([017d81a](https://github.com/tmac1973/haruspex/commit/017d81ac6b81c6d901a4e6311da471b5af704668))
* **server:** a browser starts from the signed-in user's settings, not the last user's ([#1905](https://github.com/tmac1973/haruspex/issues/1905)) ([4cbf9b1](https://github.com/tmac1973/haruspex/commit/4cbf9b19e6d8ee70833a6b9a43f88797efcdcbac))
* **server:** a page show_preview serves gets its preview button in the browser ([#1902](https://github.com/tmac1973/haruspex/issues/1902)) ([4aaf5fa](https://github.com/tmac1973/haruspex/commit/4aaf5fac6a150bb9d98d04653d15523ade9090f0))
* **server:** a sandboxed user's terminal shows its output and starts in its memory scope ([#1895](https://github.com/tmac1973/haruspex/issues/1895)) ([953eeb0](https://github.com/tmac1973/haruspex/commit/953eeb03a33eb14b61fa124bb3e8c3ed4ee56e01))
* **server:** a stale cookie no longer locks sign-in out; a Sign out button ([#1801](https://github.com/tmac1973/haruspex/issues/1801)) ([4d67d22](https://github.com/tmac1973/haruspex/commit/4d67d221014bfc7c6557601dbf866f005c25a25a))
* **server:** each user's shell turns are their own, with a terminal or not ([#1834](https://github.com/tmac1973/haruspex/issues/1834)) ([a536034](https://github.com/tmac1973/haruspex/commit/a536034a9bf9b796cacb8819aa8790053dbee556))
* **server:** keep pr comments and notice bodies out of the log, recover poisoned locks ([#1874](https://github.com/tmac1973/haruspex/issues/1874)) ([95a3304](https://github.com/tmac1973/haruspex/commit/95a33048ab94c123e9b8048a10be453628cd7e04))
* **server:** keep the server's keychain secrets apart from the desktop app's ([#1838](https://github.com/tmac1973/haruspex/issues/1838)) ([39b3741](https://github.com/tmac1973/haruspex/commit/39b374184fb2b7bbe0ed2f3c34e70db6bde233be))
* **server:** log koko's routine output at debug, not as warnings ([#1900](https://github.com/tmac1973/haruspex/issues/1900)) ([f8b8a56](https://github.com/tmac1973/haruspex/commit/f8b8a56e864ef607647823a49d438078d2d6a403))
* **server:** restart for a new guest link address after answering, and ask for one on loopback ([#1858](https://github.com/tmac1973/haruspex/issues/1858)) ([e14ab1f](https://github.com/tmac1973/haruspex/commit/e14ab1f816e38c970e6142370e1a683421823392))
* **server:** say when a guest link can't reach a server on this computer only, and log admin reads at debug ([#1897](https://github.com/tmac1973/haruspex/issues/1897)) ([4bcb921](https://github.com/tmac1973/haruspex/commit/4bcb92189dd9cec282fb53f83b30ef6d8c30c048))
* **server:** settings → remote control shows the served port, a qr code for a device, and when to reload ([#1898](https://github.com/tmac1973/haruspex/issues/1898)) ([dcafd6c](https://github.com/tmac1973/haruspex/commit/dcafd6c7d125d5c4ff8588ebd1ea907ec9a86419))
* **server:** speech starts on a server, waiting out koko's first download ([#1899](https://github.com/tmac1973/haruspex/issues/1899)) ([41e4e35](https://github.com/tmac1973/haruspex/commit/41e4e35f92eec912aafbdf7e941d144ff9f02499))
* **server:** stop a browser asking a windowless server for window prompts ([#1799](https://github.com/tmac1973/haruspex/issues/1799)) ([a3558ab](https://github.com/tmac1973/haruspex/commit/a3558ab3d285f75b76f6a2cc7fea67d97cc738be))
* **server:** warn when the link address names a port the server isn't on ([#1903](https://github.com/tmac1973/haruspex/issues/1903)) ([97e4291](https://github.com/tmac1973/haruspex/commit/97e4291043e7c32e7a5ed48caa03b0216ffeea59))
* **settings:** follow the local server's status in a browser on a remote backend ([#1754](https://github.com/tmac1973/haruspex/issues/1754)) ([2128c70](https://github.com/tmac1973/haruspex/commit/2128c70a1ba8698cb6a782a3a944b26b02767869))
* **settings:** stack the rail above the pane on a narrow screen ([#1800](https://github.com/tmac1973/haruspex/issues/1800)) ([9915086](https://github.com/tmac1973/haruspex/commit/991508622f60ba860ffcc42e4111f87e1deba916))
* **settings:** stop a test picture or clip a browser started ([#1765](https://github.com/tmac1973/haruspex/issues/1765)) ([6d01bf3](https://github.com/tmac1973/haruspex/commit/6d01bf342c7ac9f8eab1ff0c6799afa70ef3a599))
* **shell:** a core Shell turn gets Think, the repo's AGENTS.md and a summary of older turns, and shows its speed and why it stopped ([#1597](https://github.com/tmac1973/haruspex/issues/1597)) ([fc0cffd](https://github.com/tmac1973/haruspex/commit/fc0cffd2510b5cf05f5ec7197eccb0db9e7f79e1))
* **shell:** bring a detached tab back with its name ([#1772](https://github.com/tmac1973/haruspex/issues/1772)) ([5abbd00](https://github.com/tmac1973/haruspex/commit/5abbd009d0f318e760fb5eaf60005321cc0ad988))
* **shell:** fish runs the agent's commands without a 10 s stall ([#1829](https://github.com/tmac1973/haruspex/issues/1829)) ([1ad686b](https://github.com/tmac1973/haruspex/commit/1ad686b8bad60161c6f3e9795d733dfefeaccecb))
* **shell:** run the user's .zshenv in the shell tab and give zsh its ZDOTDIR back ([#1771](https://github.com/tmac1973/haruspex/issues/1771)) ([ac9daef](https://github.com/tmac1973/haruspex/commit/ac9daefc20553dbaa7df2f92891a75d711e092a8))
* **shell:** stop always releases the prompt when a turn's end is lost ([#1826](https://github.com/tmac1973/haruspex/issues/1826)) ([579d085](https://github.com/tmac1973/haruspex/commit/579d085de2087a648d4f26f6642d2ec1b7f5c4d8))
* **shell:** the agent's command waits for a password you type ([#1831](https://github.com/tmac1973/haruspex/issues/1831)) ([2a9ab5d](https://github.com/tmac1973/haruspex/commit/2a9ab5de7f8b0da8df6b986889810c0d303a45e2)), closes [#1828](https://github.com/tmac1973/haruspex/issues/1828)
* **speech:** read answers aloud in a browser ([#1743](https://github.com/tmac1973/haruspex/issues/1743)) ([747214c](https://github.com/tmac1973/haruspex/commit/747214cbb4a8121456290e058acfff15e03c9fb3))
* **tasks:** don't try the window's player for a render in a browser ([#1752](https://github.com/tmac1973/haruspex/issues/1752)) ([af862c7](https://github.com/tmac1973/haruspex/commit/af862c72a94c919a88ede08646db75e8691e7d00))
* the window reads a section another device changed as its own command gives it ([#1650](https://github.com/tmac1973/haruspex/issues/1650)) ([179708a](https://github.com/tmac1973/haruspex/commit/179708a45d2789e096d5bc6c26305299a52236a7))
* **tools:** a save with no folder says to leave out path ([#1906](https://github.com/tmac1973/haruspex/issues/1906)) ([42cbcc3](https://github.com/tmac1973/haruspex/commit/42cbcc3a4b6f27f9d1a682a5367437bf415ab396))
* **tools:** keep run_command output a background child held, and align core's feedback tool ([#1909](https://github.com/tmac1973/haruspex/issues/1909)) ([7c7913c](https://github.com/tmac1973/haruspex/commit/7c7913cba30fb93d7d11c93a334aa2eee644a85c)), closes [#1910](https://github.com/tmac1973/haruspex/issues/1910)
* **tools:** let a host tool run beside others when its meta says so ([#1774](https://github.com/tmac1973/haruspex/issues/1774)) ([b1674eb](https://github.com/tmac1973/haruspex/commit/b1674eb935f60bcfb9cc05de54e203b55572269c))
* **tools:** name the tools each loadable family holds back ([#1773](https://github.com/tmac1973/haruspex/issues/1773)) ([574ff25](https://github.com/tmac1973/haruspex/commit/574ff257fe731ac5e26e2f7ba873330a355bd746))
* **tools:** tell the model when the user kept both copies ([#1760](https://github.com/tmac1973/haruspex/issues/1760)) ([adf5f4d](https://github.com/tmac1973/haruspex/commit/adf5f4d06c38132c6fb780badb32136a350209f0))
* **video:** draw a toolchest upscale's progress over its passes ([#1770](https://github.com/tmac1973/haruspex/issues/1770)) ([16616be](https://github.com/tmac1973/haruspex/commit/16616bee1cc669f8d14820f6da1969c4504fa315))
* **web:** a browser doesn't start the desktop's own work ([#1631](https://github.com/tmac1973/haruspex/issues/1631)) ([64c40f1](https://github.com/tmac1973/haruspex/commit/64c40f1e11f68120f9172782501c69f1339a2ae1))
* **web:** chat image drops and Home's recent runs work in a browser ([#1633](https://github.com/tmac1973/haruspex/issues/1633)) ([611d14d](https://github.com/tmac1973/haruspex/commit/611d14dafc7af8d5b970845125b4e03169519d04))
* **web:** settings a browser can't change say so ([#1627](https://github.com/tmac1973/haruspex/issues/1627)) ([e538937](https://github.com/tmac1973/haruspex/commit/e53893786a5d831edf46723cd9bcc4debdfe0490))
* **web:** the folder picker's Hidden folders toggle works ([#1623](https://github.com/tmac1973/haruspex/issues/1623)) ([d306fed](https://github.com/tmac1973/haruspex/commit/d306fed8524a716bcce6dfb3d9897d7a718733bf))
* **web:** zoom and chat memory work in a browser ([#1632](https://github.com/tmac1973/haruspex/issues/1632)) ([b0b9442](https://github.com/tmac1973/haruspex/commit/b0b94423d34edb8876d523b174f34fe288322ecc))
* **windows:** start netstat, the pid lookup and the python runner with no console window ([#1804](https://github.com/tmac1973/haruspex/issues/1804)) ([d70324c](https://github.com/tmac1973/haruspex/commit/d70324cd27979340fbe90925033a1b602b12322f))


### Code Refactoring

* **core:** move the image pipeline into haruspex-core as image_ops ([#1569](https://github.com/tmac1973/haruspex/issues/1569)) ([b9411b6](https://github.com/tmac1973/haruspex/commit/b9411b68fdb41981345dd1f987b617f3668a142c))
* **db:** rename Database to InstanceDb ([#1815](https://github.com/tmac1973/haruspex/issues/1815)) ([5ce5ba6](https://github.com/tmac1973/haruspex/commit/5ce5ba6769dc4b9c3769700b59d95c6622e92d01))
* **frontend:** split registry, chat, and code God-files and adopt typed RPC ([#1526](https://github.com/tmac1973/haruspex/issues/1526)) ([217d026](https://github.com/tmac1973/haruspex/commit/217d026d402755a87880116108e875ef4d7ca80f))
* **ipc:** typed rpc for skills, folders, secrets and image tools ([#1878](https://github.com/tmac1973/haruspex/issues/1878)) ([e210126](https://github.com/tmac1973/haruspex/commit/e210126dea4efcd503938803031a4c209b77f6cb))
* **media:** share the toolchest job follower, koko's speech request and duplicated constants ([#1873](https://github.com/tmac1973/haruspex/issues/1873)) ([7f84c90](https://github.com/tmac1973/haruspex/commit/7f84c90fcaf5bbebb995f16842ea2f830b3348a2))
* one copy of the rpc argument helpers and the app data folder lookup ([#1877](https://github.com/tmac1973/haruspex/issues/1877)) ([5a2e698](https://github.com/tmac1973/haruspex/commit/5a2e69839b6addfd0a66d268711f41c0189df355))
* **rust:** break 28-module backend cycles, restore db leaf, and add CI cycle guard ([#1523](https://github.com/tmac1973/haruspex/issues/1523)) ([251b6a4](https://github.com/tmac1973/haruspex/commit/251b6a411dc3db8eb578636aec613756b9cc89fb))
* **services:** move calendars, contacts and cameras into haruspex-services ([#1720](https://github.com/tmac1973/haruspex/issues/1720)) ([4ce853f](https://github.com/tmac1973/haruspex/commit/4ce853f39a7b8aaa39eb62437be922de54478d79))
* **services:** move llama-server and the image engine into haruspex-services ([#1712](https://github.com/tmac1973/haruspex/issues/1712)) ([be36684](https://github.com/tmac1973/haruspex/commit/be3668466baf281436d3cfebb65653125d7c8302))
* **services:** move models, memory, hardware, logs, feedback, inference probe and rerank into haruspex-services ([#1721](https://github.com/tmac1973/haruspex/issues/1721)) ([bddc292](https://github.com/tmac1973/haruspex/commit/bddc2924990626181d9978cd1fee60e7dae24a6a))
* **services:** move secrets, web search and email into a tauri-free haruspex-services crate ([#1705](https://github.com/tmac1973/haruspex/issues/1705)) ([5222a2d](https://github.com/tmac1973/haruspex/commit/5222a2d36ed342065de41a91ab2745665246a9f1))
* **services:** move terminals into haruspex-services ([#1707](https://github.com/tmac1973/haruspex/issues/1707)) ([0d102b5](https://github.com/tmac1973/haruspex/commit/0d102b521d7a9a2a1f80f901108e4898ab36a311))
* **services:** move the file tools into haruspex-services ([#1713](https://github.com/tmac1973/haruspex/issues/1713)) ([88a9ad0](https://github.com/tmac1973/haruspex/commit/88a9ad0466af215bd0e458265694591fba0f8054))
* **services:** move the image, music and speech server clients into haruspex-services ([#1715](https://github.com/tmac1973/haruspex/issues/1715)) ([905c4f2](https://github.com/tmac1973/haruspex/commit/905c4f251a21d83b74c4e56d576aad935db6f4db))
* **services:** move the mcp supervisor and its tool bridge into haruspex-services ([#1706](https://github.com/tmac1973/haruspex/issues/1706)) ([e16455b](https://github.com/tmac1973/haruspex/commit/e16455bb85d07018b492020fc851a59ac3a3059c))
* **services:** move the media host tools into haruspex-services ([#1718](https://github.com/tmac1973/haruspex/issues/1718)) ([b496189](https://github.com/tmac1973/haruspex/commit/b4961897d82c3e96197fe3fec268bd3159a090e7))
* **services:** move the office writers, pdf pages and check_3d into haruspex-services ([#1719](https://github.com/tmac1973/haruspex/issues/1719)) ([69f14bc](https://github.com/tmac1973/haruspex/commit/69f14bc809cd931873223622416cac23e9f5be5f))
* **services:** move the owner api state and reconcile into haruspex-services ([#1723](https://github.com/tmac1973/haruspex/issues/1723)) ([6c89c9d](https://github.com/tmac1973/haruspex/commit/6c89c9d11247f25c52c06629f3da31e813fe4491))
* **services:** move the owner host rpc into haruspex-services ([#1722](https://github.com/tmac1973/haruspex/issues/1722)) ([45d1172](https://github.com/tmac1973/haruspex/commit/45d117251ada9613f47c319569813e09a780fde7))
* **services:** move the owner media resolver into haruspex-services ([#1709](https://github.com/tmac1973/haruspex/issues/1709)) ([1007fd5](https://github.com/tmac1973/haruspex/commit/1007fd5e06a2694045557c1f4d29791d70b3eb2c))
* **services:** move the owner server into haruspex-services ([#1708](https://github.com/tmac1973/haruspex/issues/1708)) ([f7a031e](https://github.com/tmac1973/haruspex/commit/f7a031e01ebc9e7dc0c2e69e4a839f8509589f85))
* **services:** move the speech sidecars into haruspex-services ([#1711](https://github.com/tmac1973/haruspex/issues/1711)) ([ebac9c8](https://github.com/tmac1973/haruspex/commit/ebac9c8e3372ce1bfcd19f33ad8d1e098d5ad62f))
* **services:** move the video tools and background tasks into haruspex-services ([#1714](https://github.com/tmac1973/haruspex/issues/1714)) ([d9fed2a](https://github.com/tmac1973/haruspex/commit/d9fed2afa29155e3fc683525046896bf7b28b9b0))
* **services:** move the video, saving, speech and voice helpers into haruspex-services ([#1716](https://github.com/tmac1973/haruspex/issues/1716)) ([4f94a6c](https://github.com/tmac1973/haruspex/commit/4f94a6c66856ecadbb9d91d6933b8f5582e32065))
* **services:** spawn sidecars without the tauri shell plugin ([#1710](https://github.com/tmac1973/haruspex/issues/1710)) ([c57aa7f](https://github.com/tmac1973/haruspex/commit/c57aa7f7dc3d990142963ccede9c29b5ca0c0f43))
* share small rust helpers and test wsl_path ([#1875](https://github.com/tmac1973/haruspex/issues/1875)) ([d7ea546](https://github.com/tmac1973/haruspex/commit/d7ea546f215d0ee8279283f345c97f4d6470bc16))


### Documentation

* **guide:** say a background report waits after you stop a turn ([#1796](https://github.com/tmac1973/haruspex/issues/1796)) ([cbbb3a3](https://github.com/tmac1973/haruspex/commit/cbbb3a3b28293135d6104ec32e182ff7f7338b7b))
* **plan:** add phased 0.3.x haruspex-core architectural modernization plan ([#1522](https://github.com/tmac1973/haruspex/issues/1522)) ([6238cc1](https://github.com/tmac1973/haruspex/commit/6238cc1c46fcd3cc175e404b6a3dc17e13a8648b))
* **server:** say where code projects live on a server ([#1842](https://github.com/tmac1973/haruspex/issues/1842)) ([a988075](https://github.com/tmac1973/haruspex/commit/a98807541fbe1a5f120fb6da3af05fadec12e044))
* **server:** set up folders, shared groups and own login terminals for users ([#1833](https://github.com/tmac1973/haruspex/issues/1833)) ([8eb4dd6](https://github.com/tmac1973/haruspex/commit/8eb4dd6a1564d378c5ee81ade0a9dcf0f0820d72))

## [0.2.28](https://github.com/tmac1973/haruspex/compare/v0.2.27...v0.2.28) (2026-12-02)


### Features

* **mcp:** per-surface defaults and per-session Code Extras access control ([#1513](https://github.com/tmac1973/haruspex/issues/1513)) ([1e8204a](https://github.com/tmac1973/haruspex/commit/1e8204aad09dcd10eed776a9267002c1ca9f312a))
* **settings:** check all generation models against their servers ([#1517](https://github.com/tmac1973/haruspex/issues/1517)) ([fd4cc0c](https://github.com/tmac1973/haruspex/commit/fd4cc0c08e0b4a194a74c0a0667fb92a08abdd3a))


### Bug Fixes

* **log:** don't panic when stderr has no reader ([#1516](https://github.com/tmac1973/haruspex/issues/1516)) ([0533cab](https://github.com/tmac1973/haruspex/commit/0533cab9ddaf3439e8567d7be62f51ecf0c11b97))
* **release:** build the app crate at opt-level s on Linux ([#1514](https://github.com/tmac1973/haruspex/issues/1514)) ([1cbc5c3](https://github.com/tmac1973/haruspex/commit/1cbc5c3635380eaaabfc1db99c2c906d11e32c60))

## [0.2.27](https://github.com/tmac1973/haruspex/compare/v0.2.26...v0.2.27) (2026-12-01)


### Features

* **agent:** flexible turn limits, stuckness detection, and pause checkpoints ([#1488](https://github.com/tmac1973/haruspex/issues/1488)) ([b00b96f](https://github.com/tmac1973/haruspex/commit/b00b96fca1f616c24bb95915dbd2806c93b18186))
* **agent:** give the model a scratch folder of its own ([#1486](https://github.com/tmac1973/haruspex/issues/1486)) ([23ab2ed](https://github.com/tmac1973/haruspex/commit/23ab2ed0a268028923123539d18dea332a501d08))
* **code:** a session on another computer offers that computer's saved servers ([#1426](https://github.com/tmac1973/haruspex/issues/1426)) ([6bdeb14](https://github.com/tmac1973/haruspex/commit/6bdeb147c0d2e90272f1305626c27f44abce5b9c))
* **code:** add a GitHub PR client over gh and the GitHub MCP server ([#1419](https://github.com/tmac1973/haruspex/issues/1419)) ([0af8016](https://github.com/tmac1973/haruspex/commit/0af80160ecf06e4755d43740132cde1647afb876))
* **code:** make the subtask round limit a setting ([#1482](https://github.com/tmac1973/haruspex/issues/1482)) ([39caf9d](https://github.com/tmac1973/haruspex/commit/39caf9d051806dce734987103b670ecc776deb75))
* **code:** notify when a watched pull request changes ([#1433](https://github.com/tmac1973/haruspex/issues/1433)) ([bd16c57](https://github.com/tmac1973/haruspex/commit/bd16c578683ee6a5fc51cc0d8f3e4ca03f6bc29a))
* **code:** show and bind the pull request a Code session opened ([#1429](https://github.com/tmac1973/haruspex/issues/1429)) ([4a8c2fd](https://github.com/tmac1973/haruspex/commit/4a8c2fd910f93efece414455685a470f866a6d13))
* **code:** store a Code session's bound pull request ([#1423](https://github.com/tmac1973/haruspex/issues/1423)) ([0b4e797](https://github.com/tmac1973/haruspex/commit/0b4e79735d252fc66a7b07282f8d4b6f2c4d9c74))
* **code:** turn on GitHub auto-merge from a session's PR badge ([#1435](https://github.com/tmac1973/haruspex/issues/1435)) ([20640c4](https://github.com/tmac1973/haruspex/commit/20640c47d6204483d6f0ce23c0364a866ef85c11))
* **code:** wake a session to fix its pull request's failures ([#1439](https://github.com/tmac1973/haruspex/issues/1439)) ([29b8985](https://github.com/tmac1973/haruspex/commit/29b8985215968b2d4bdcf178e4e9e8aab3d5389b))
* **code:** watch bound pull requests and emit their changes ([#1425](https://github.com/tmac1973/haruspex/issues/1425)) ([5813186](https://github.com/tmac1973/haruspex/commit/5813186ca0bf96bff941b3ef785e77c1f250ae83))
* **github-requests:** /haruspex fix opens a draft PR from a confined run ([#1442](https://github.com/tmac1973/haruspex/issues/1442)) ([5c2d4a1](https://github.com/tmac1973/haruspex/commit/5c2d4a10942644da056852e85e56734735649c9a))
* **github-requests:** a job that investigates /haruspex comments on issues ([#1427](https://github.com/tmac1973/haruspex/issues/1427)) ([1cefd89](https://github.com/tmac1973/haruspex/commit/1cefd894cac9dc2a5b60212ebb6eb6c047399ae5))
* **github-requests:** request store and trigger triage ([#1416](https://github.com/tmac1973/haruspex/issues/1416)) ([c0c20bd](https://github.com/tmac1973/haruspex/commit/c0c20bd9abfbfeaa8df6e9de368152e1f18a187f))
* **github:** issue thread, comment and draft PR calls for GitHub requests ([#1420](https://github.com/tmac1973/haruspex/issues/1420)) ([26e6384](https://github.com/tmac1973/haruspex/commit/26e6384ebe1092f9816691203b831a3607b6f4b7))
* **github:** let Home's GitHub features use GitHub (sign in), and retry rmcp's dropped parameter headers ([#1473](https://github.com/tmac1973/haruspex/issues/1473)) ([c94a1a7](https://github.com/tmac1973/haruspex/commit/c94a1a7975308d4d970d6ebe5a7d760d7e5e26f7))
* **home:** GitHub requests card ([#1431](https://github.com/tmac1973/haruspex/issues/1431)) ([2319fd8](https://github.com/tmac1973/haruspex/commit/2319fd807088739d6af07f07810ab0d81148e693))
* **home:** let a card be tall, or tall and wide ([#1469](https://github.com/tmac1973/haruspex/issues/1469)) ([eba1788](https://github.com/tmac1973/haruspex/commit/eba17882dc813a3ab2f1650ec95513aa5cd5ad9e))
* **jobs:** a blank context, vision or key follows the saved server ([#1418](https://github.com/tmac1973/haruspex/issues/1418)) ([5b4bbaa](https://github.com/tmac1973/haruspex/commit/5b4bbaa9317eb1ce8b8da5abe8f260834fb7c05d))
* **jobs:** confined autonomous-coding runs with no web tools and no network ([#1438](https://github.com/tmac1973/haruspex/issues/1438)) ([06a2b36](https://github.com/tmac1973/haruspex/commit/06a2b36dffb93a7dd8dea499d2fa3975a0992c98))
* **jobs:** draft GitHub requests jobs from a chat, tell a session its PR ended, and show Auto-fix the failures ([#1454](https://github.com/tmac1973/haruspex/issues/1454)) ([88238a5](https://github.com/tmac1973/haruspex/commit/88238a5ced6e0c1db3a2ade54469d4aa4bec6d03)), closes [#1453](https://github.com/tmac1973/haruspex/issues/1453)
* **jobs:** model pickers fill from saved servers and remember what you type ([#1424](https://github.com/tmac1973/haruspex/issues/1424)) ([dd81ba6](https://github.com/tmac1973/haruspex/commit/dd81ba6747e573421512fa16638371690aafc22c))
* **jobs:** per-request git worktrees and a working-dir override for job turns ([#1422](https://github.com/tmac1973/haruspex/issues/1422)) ([0811e52](https://github.com/tmac1973/haruspex/commit/0811e529302611237e56459f4a4c38f22e3cad46))
* **jobs:** push a request worktree's haruspex/issue branch, and only that ([#1441](https://github.com/tmac1973/haruspex/issues/1441)) ([214445a](https://github.com/tmac1973/haruspex/commit/214445ad2275e8894081f94355382677c26b76f7))
* **mcp:** add Linear to the catalog as a hosted sign-in server ([#1474](https://github.com/tmac1973/haruspex/issues/1474)) ([98b232f](https://github.com/tmac1973/haruspex/commit/98b232f536dfcd846604650eafa02916958a9fc2))
* **mcp:** add Sentry to the catalog as a hosted sign-in server ([#1475](https://github.com/tmac1973/haruspex/issues/1475)) ([0c2bfa9](https://github.com/tmac1973/haruspex/commit/0c2bfa91f8e3df287c0099b760bd40b1d5dfcab1))
* **mcp:** add Suno to the catalog, with a terms line on catalog cards ([#1476](https://github.com/tmac1973/haruspex/issues/1476)) ([bfe230f](https://github.com/tmac1973/haruspex/commit/bfe230fd42b735364e965af98c64b6ec626f4e20))
* **mcp:** catalog in a searchable modal with icons, and Notion as a hosted entry ([#1464](https://github.com/tmac1973/haruspex/issues/1464)) ([70c78e9](https://github.com/tmac1973/haruspex/commit/70c78e96461158c80af61a481acd432430879c2d))
* **mcp:** keep a sign-in's client secret, and sign in as the user's own app ([#1468](https://github.com/tmac1973/haruspex/issues/1468)) ([537dc9c](https://github.com/tmac1973/haruspex/commit/537dc9c6468e201cd73b9ce3306cf73c1edc8e3b))
* **mcp:** sign in to GitHub's hosted MCP server as Haruspex's own app ([#1472](https://github.com/tmac1973/haruspex/issues/1472)) ([407a49e](https://github.com/tmac1973/haruspex/commit/407a49e60ba65140052b3b4884b2d648b3d296e4))
* **mcp:** sign in to remote MCP servers in the browser ([#1455](https://github.com/tmac1973/haruspex/issues/1455)) ([2fb1661](https://github.com/tmac1973/haruspex/commit/2fb1661ece05a7ac40ddfaa348af29d983c87d88))
* **mcp:** sign in with Haruspex's client ID metadata document where servers take it ([#1471](https://github.com/tmac1973/haruspex/issues/1471)) ([e4bcf05](https://github.com/tmac1973/haruspex/commit/e4bcf057a8845f4bbf8cc7df3bfcb8c243f70eb0))
* **notebooks:** cap the tag chips, with "+N more" to find the rest ([#1407](https://github.com/tmac1973/haruspex/issues/1407)) ([40be0d1](https://github.com/tmac1973/haruspex/commit/40be0d1328aaec70ce29f5829acc526f0fa48ba4))
* **notebooks:** chart cards that redraw when their table changes ([#1484](https://github.com/tmac1973/haruspex/issues/1484)) ([256d6e9](https://github.com/tmac1973/haruspex/commit/256d6e9cafb46d4dd83aed4ad20ff91204f10bd3))
* **notebooks:** give a notebook's chat a working folder ([#1405](https://github.com/tmac1973/haruspex/issues/1405)) ([57e4a94](https://github.com/tmac1973/haruspex/commit/57e4a94f3321f36a32f639a3cf45813c6e27f566))
* **remote:** ops for the model server and image engine, tasks.get, keyless generation servers ([#1509](https://github.com/tmac1973/haruspex/issues/1509)) ([b29505e](https://github.com/tmac1973/haruspex/commit/b29505e477a11d9fefc8ed495c62863ef609f709)), closes [#1505](https://github.com/tmac1973/haruspex/issues/1505)
* **settings:** add an API key from any key picker ([#1414](https://github.com/tmac1973/haruspex/issues/1414)) ([5f3cf6e](https://github.com/tmac1973/haruspex/commit/5f3cf6e6fc4321db31c068f93689b08bbbc7adeb))
* **settings:** manage saved inference servers in Settings → Inference ([#1421](https://github.com/tmac1973/haruspex/issues/1421)) ([1a82a5c](https://github.com/tmac1973/haruspex/commit/1a82a5cc1cb94d18811d9344f33fc750f668205c))
* **settings:** move API keys to their own Settings tab ([#1412](https://github.com/tmac1973/haruspex/issues/1412)) ([b4ff65c](https://github.com/tmac1973/haruspex/commit/b4ff65c8c71d0a1465f0de9b7156f5e5ac337b82))
* **settings:** show where each API key is used and warn before deleting one ([#1428](https://github.com/tmac1973/haruspex/issues/1428)) ([6a3bd97](https://github.com/tmac1973/haruspex/commit/6a3bd97b3b637ed6627a7ba80d3e5356046fc9c1))
* **shell:** a no-network, scrubbed-env command sandbox and its probe ([#1434](https://github.com/tmac1973/haruspex/issues/1434)) ([551897c](https://github.com/tmac1973/haruspex/commit/551897c90de110ab97a33606428f129ee1b30264))
* **site:** publish Haruspex's OAuth client ID metadata document ([#1470](https://github.com/tmac1973/haruspex/issues/1470)) ([386146b](https://github.com/tmac1973/haruspex/commit/386146b55593edfd03172066930c3d69e6865b2d))
* **ui:** consistent working dots on every tab ([#1443](https://github.com/tmac1973/haruspex/issues/1443)) ([508f436](https://github.com/tmac1973/haruspex/commit/508f43611c33367ff467f4367bb3a8f58104c9dd))
* **video-sequence:** continue clips from the last second on llama-toolchest ([#1479](https://github.com/tmac1973/haruspex/issues/1479)) ([7469ef3](https://github.com/tmac1973/haruspex/commit/7469ef3771f6cb99c12402e2d5416ab15f11414a))


### Bug Fixes

* **agent:** keep a dropped round's text and the user's answers ([#1483](https://github.com/tmac1973/haruspex/issues/1483)) ([18580ad](https://github.com/tmac1973/haruspex/commit/18580ad215b585ab928d78c04e0b63cd0e38a866))
* **agent:** retry a streamed tool round an in-band error ended, and log what it had begun ([#1406](https://github.com/tmac1973/haruspex/issues/1406)) ([870ac30](https://github.com/tmac1973/haruspex/commit/870ac301fda6010ff6be0135a1638859074eb669)), closes [#1404](https://github.com/tmac1973/haruspex/issues/1404)
* **api:** wrap tool results for Gemini so the model reads them whole ([#1447](https://github.com/tmac1973/haruspex/issues/1447)) ([c01918f](https://github.com/tmac1973/haruspex/commit/c01918fc5861f4e87ecec0a2b2f8a11dc778bf97)), closes [#1446](https://github.com/tmac1973/haruspex/issues/1446)
* **autonomous-coding:** give the README and report turns the shell rules ([#1489](https://github.com/tmac1973/haruspex/issues/1489)) ([89a4571](https://github.com/tmac1973/haruspex/commit/89a4571f167ac5b23e7456047bfe91e8824caf65))
* **build:** keep the Linux sidecars' rpaths under $ORIGIN ([#1461](https://github.com/tmac1973/haruspex/issues/1461)) ([2424458](https://github.com/tmac1973/haruspex/commit/2424458d2d4437602680aae67eb26a41b22b6b90)), closes [#1460](https://github.com/tmac1973/haruspex/issues/1460)
* denied command shows "not run", deleted job's run closes ([#1504](https://github.com/tmac1973/haruspex/issues/1504)) ([1c02c4e](https://github.com/tmac1973/haruspex/commit/1c02c4e91f08933825de6a3045f87228ff43e8ac))
* **e2e:** link the Windows test build with line tables only ([#1490](https://github.com/tmac1973/haruspex/issues/1490)) ([11e2abf](https://github.com/tmac1973/haruspex/commit/11e2abf402d8b435bab140f8e24f9ae6434d4f72))
* **github-requests:** keep a request's notes out of the fix branch's commits ([#1485](https://github.com/tmac1973/haruspex/issues/1485)) ([5d0ae6b](https://github.com/tmac1973/haruspex/commit/5d0ae6b49b7bb22c92f7ef0602b3f57b8eeb9b4b))
* **image:** the bundled engine reports the seed that drew the picture ([#1507](https://github.com/tmac1973/haruspex/issues/1507)) ([c0d580c](https://github.com/tmac1973/haruspex/commit/c0d580c7f7fef91e0587ebdf714c7ce563b63156)), closes [#1506](https://github.com/tmac1973/haruspex/issues/1506)
* **inference:** pick a saved model with Use, in Settings and in job and Code model dialogs ([#1436](https://github.com/tmac1973/haruspex/issues/1436)) ([8c8f28c](https://github.com/tmac1973/haruspex/commit/8c8f28c36061f252061eae3b4f7b7ddcb03ab1df))
* **inference:** read the context size an OpenAI-compatible model list reports ([#1408](https://github.com/tmac1973/haruspex/issues/1408)) ([5886afa](https://github.com/tmac1973/haruspex/commit/5886afaa395c65c8f9aa0cc4e40c622d0eb3d134))
* **inference:** save a probed model even when the server reports nothing about it ([#1437](https://github.com/tmac1973/haruspex/issues/1437)) ([f9812cc](https://github.com/tmac1973/haruspex/commit/f9812ccea6e61ae78a9563360766609f829a571e))
* **inference:** switch to a saved server from Saved servers and from job and Code model pickers ([#1432](https://github.com/tmac1973/haruspex/issues/1432)) ([ff0da8b](https://github.com/tmac1973/haruspex/commit/ff0da8b88f1f0b127334ce014c4dca6748af00f6))
* **mcp:** follow-ups from the sign-in hand tests ([#1477](https://github.com/tmac1973/haruspex/issues/1477)) ([6487de4](https://github.com/tmac1973/haruspex/commit/6487de46064137c1ae0c7324077cb40151b32462)), closes [#1452](https://github.com/tmac1973/haruspex/issues/1452)
* **mcp:** name a catalog entry's setup commands instead of calling them a sign-in ([#1465](https://github.com/tmac1973/haruspex/issues/1465)) ([6c402b7](https://github.com/tmac1973/haruspex/commit/6c402b7f105e4330ad956a36829e908077aab2d8))
* **mcp:** revoke sign-ins at the service, and make Stop and Enabled act now ([#1462](https://github.com/tmac1973/haruspex/issues/1462)) ([0066453](https://github.com/tmac1973/haruspex/commit/006645363be86c5f507627c61ed07119bdf99692))
* **prompt:** name only the tools a turn is offered ([#1456](https://github.com/tmac1973/haruspex/issues/1456)) ([b73bba9](https://github.com/tmac1973/haruspex/commit/b73bba9b8056335bd7a4fc711eeef46d1fb9b8d0))
* release-test findings for 0.2.27 ([#1503](https://github.com/tmac1973/haruspex/issues/1503)) ([4d576a2](https://github.com/tmac1973/haruspex/commit/4d576a27c4827b7291cd4a5b510f562a699bb11a)), closes [#1501](https://github.com/tmac1973/haruspex/issues/1501)
* **reliability:** clear failed singleton promises, recover mutexes, and centralize shared constants ([#1495](https://github.com/tmac1973/haruspex/issues/1495)) ([f6d20e6](https://github.com/tmac1973/haruspex/commit/f6d20e67f1161a9a46fb4c8bde5547211158e31d))
* **remote:** send a stored API key only to a server it's saved with ([#1508](https://github.com/tmac1973/haruspex/issues/1508)) ([f50cd21](https://github.com/tmac1973/haruspex/commit/f50cd211147238c22bc9e3de49896978dcb30908))
* **security:** tighten secret redaction, ACL, file permissions, and logging guards ([#1494](https://github.com/tmac1973/haruspex/issues/1494)) ([7cd206e](https://github.com/tmac1973/haruspex/commit/7cd206e3b973af6c3164197bc36e6189df6c2af8))
* **shell:** keep zsh's prompt wrap after powerlevel10k's precmd ([#1511](https://github.com/tmac1973/haruspex/issues/1511)) ([c901e33](https://github.com/tmac1973/haruspex/commit/c901e33d9ef00742b2e0a881b2728c9432355859))
* **tools:** act on the model feedback in [#1444](https://github.com/tmac1973/haruspex/issues/1444) ([#1445](https://github.com/tmac1973/haruspex/issues/1445)) ([b5e5e68](https://github.com/tmac1973/haruspex/commit/b5e5e687ba619dc98860a27dbd6805b71cbaff88))
* **tools:** keep a cut subtask report, and allow a rewrite after an edit ([#1450](https://github.com/tmac1973/haruspex/issues/1450)) ([0d45034](https://github.com/tmac1973/haruspex/commit/0d45034427d12ddf9147108d2fdae67d035b7b6e))
* **tools:** say tool pictures are not the user's, and what image search can't find ([#1467](https://github.com/tmac1973/haruspex/issues/1467)) ([fa6f4cf](https://github.com/tmac1973/haruspex/commit/fa6f4cf01f65e5de62041ee98f69c918d709af23)), closes [#1466](https://github.com/tmac1973/haruspex/issues/1466)
* **video-sequence:** keep speaking windows when a redo note replans ([#1480](https://github.com/tmac1973/haruspex/issues/1480)) ([b6a75e0](https://github.com/tmac1973/haruspex/commit/b6a75e0660cd7be2290f95bfb5a55149afab20e8))
* **video-sequence:** keep speech out of a continued clip's prompt ([#1481](https://github.com/tmac1973/haruspex/issues/1481)) ([2258010](https://github.com/tmac1973/haruspex/commit/2258010ceccba3e3c8d547382e3a0ad1d55a72b5))
* **web:** keep following notebook changes after pairing ([#1491](https://github.com/tmac1973/haruspex/issues/1491)) ([c3ed376](https://github.com/tmac1973/haruspex/commit/c3ed376a2883b3c101e0c07e4bd2cbe809e1c5c5))


### Code Refactoring

* **frontend:** unify store routing, confirm dialogs, and shared helpers ([#1496](https://github.com/tmac1973/haruspex/issues/1496)) ([c70aeab](https://github.com/tmac1973/haruspex/commit/c70aeaba3f26ce36f9b6c05904a7c4955fd9226d))
* **generation:** deduplicate entry CRUD stores and editor controllers ([#1497](https://github.com/tmac1973/haruspex/issues/1497)) ([cb2d06e](https://github.com/tmac1973/haruspex/commit/cb2d06e7c7dc2261b53aa34bdd175db3ebc6671e))
* **inference:** keep each remote server's key, context and vision in one saved-server list ([#1417](https://github.com/tmac1973/haruspex/issues/1417)) ([5b57c0e](https://github.com/tmac1973/haruspex/commit/5b57c0efebb6ce56058cac7fcedcdfce1f53d9c8))
* **video:** share MLT filter inspection, XML builders, and audio helpers ([#1498](https://github.com/tmac1973/haruspex/issues/1498)) ([4de3514](https://github.com/tmac1973/haruspex/commit/4de351403eec4c22cec8d6a43d75d68f5063adcf))


### Documentation

* **plan:** archive the finished PR watching plan ([#1440](https://github.com/tmac1973/haruspex/issues/1440)) ([e34d032](https://github.com/tmac1973/haruspex/commit/e34d0329ab40cf35f67c18a54abe17dbc7ce418a))
* **plan:** archive the finished saved servers and API keys plan ([#1430](https://github.com/tmac1973/haruspex/issues/1430)) ([4f88434](https://github.com/tmac1973/haruspex/commit/4f884349bc7e3cf1a0de45cb606ce5c263d9958e))
* **plan:** saved remote servers and an API keys tab ([#1411](https://github.com/tmac1973/haruspex/issues/1411)) ([0e2bfe2](https://github.com/tmac1973/haruspex/commit/0e2bfe2dcddf6d56715a426d4cbd3e633bfe074b))
* **readme:** add Home and Notebooks screenshots ([#1413](https://github.com/tmac1973/haruspex/issues/1413)) ([d2ab1e4](https://github.com/tmac1973/haruspex/commit/d2ab1e46ec29fb883b248dfc803e517a335ff5d0))

## [0.2.26](https://github.com/tmac1973/haruspex/compare/v0.2.25...v0.2.26) (2026-11-28)


### Features

* **agent:** keep trimmed tool results, and let the model read them back ([#1300](https://github.com/tmac1973/haruspex/issues/1300)) ([69699cf](https://github.com/tmac1973/haruspex/commit/69699cf4c873954b0a54c31d9f0a1a81f8ad558b)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **agent:** log how much of each prompt llama-server read from its cache ([#1287](https://github.com/tmac1973/haruspex/issues/1287)) ([4b5efb1](https://github.com/tmac1973/haruspex/commit/4b5efb16654b1e763f5dfe4d7646c79d0fe22ef1)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **image,video:** name the backend in generation tool results ([#1322](https://github.com/tmac1973/haruspex/issues/1322)) ([85535be](https://github.com/tmac1973/haruspex/commit/85535bef3cb9613a5256e74602243612e45b9175))
* **image,video:** record what OpenRouter charged, and keep a running total ([#1330](https://github.com/tmac1973/haruspex/issues/1330)) ([5ec0e6a](https://github.com/tmac1973/haruspex/commit/5ec0e6aa56ee801968ccd65e62b8c27eaa5f2136))
* **image:** move Ming-Image to 0.2 Design ([#1348](https://github.com/tmac1973/haruspex/issues/1348)) ([1caedc1](https://github.com/tmac1973/haruspex/commit/1caedc14db6218aba4b2b694adf199efd408cf93)), closes [#1341](https://github.com/tmac1973/haruspex/issues/1341)
* **image:** OpenRouter as an image backend ([#1311](https://github.com/tmac1973/haruspex/issues/1311)) ([45b60f0](https://github.com/tmac1973/haruspex/commit/45b60f076a8fc343efa5592453ecf7963a5b3cb0)), closes [#1278](https://github.com/tmac1973/haruspex/issues/1278)
* **jobs:** archive jobs out of the list ([#1307](https://github.com/tmac1973/haruspex/issues/1307)) ([8278788](https://github.com/tmac1973/haruspex/commit/82787889df536ccbfe2130c20b6222cb936b95a4))
* **jobs:** keep one notebook of an audit's findings up to date ([#1360](https://github.com/tmac1973/haruspex/issues/1360)) ([69802cc](https://github.com/tmac1973/haruspex/commit/69802ccafec1ab8fdae6675b0fef6c4d3000853c))
* **jobs:** offer recall_result to job stages that read, run or fetch ([#1314](https://github.com/tmac1973/haruspex/issues/1314)) ([8cd5f71](https://github.com/tmac1973/haruspex/commit/8cd5f717d0cd3f6bea50448b674ffed544ffcde7)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **jobs:** save an audit's findings to a notebook ([#1356](https://github.com/tmac1973/haruspex/issues/1356)) ([3682fd5](https://github.com/tmac1973/haruspex/commit/3682fd57aa604b9a7d5539022b39e58a8fb41ae7))
* **jobs:** save each audit run's findings to a new notebook ([#1358](https://github.com/tmac1973/haruspex/issues/1358)) ([13caeb3](https://github.com/tmac1973/haruspex/commit/13caeb39820dc8151bbea4a1db954fc7ebc127ec))
* **licences:** add the licences of the code llama.cpp bundles ([#1333](https://github.com/tmac1973/haruspex/issues/1333)) ([a00aff0](https://github.com/tmac1973/haruspex/commit/a00aff0e8c59d01ade39bf477f0a197317948046)), closes [#991](https://github.com/tmac1973/haruspex/issues/991)
* **licences:** add the licences of the code whisper.cpp and sd-server bundle ([#1337](https://github.com/tmac1973/haruspex/issues/1337)) ([9ff32e2](https://github.com/tmac1973/haruspex/commit/9ff32e23a41101f415e20ec36082974b1101ed1c)), closes [#991](https://github.com/tmac1973/haruspex/issues/991)
* **licences:** add the npm code in sd-server's web UI ([#1338](https://github.com/tmac1973/haruspex/issues/1338)) ([9e78bd9](https://github.com/tmac1973/haruspex/commit/9e78bd91a5fd3fc7d54b8bb4354eec4c32b0fbe2)), closes [#991](https://github.com/tmac1973/haruspex/issues/991)
* **licences:** list Rust crates, Python wheels and program licence texts ([#1325](https://github.com/tmac1973/haruspex/issues/1325)) ([72d1143](https://github.com/tmac1973/haruspex/commit/72d114331a5e7bf790fab0188979a7522de4b8e2))
* **licences:** list the crates koko is built from, and ONNX Runtime ([#1331](https://github.com/tmac1973/haruspex/issues/1331)) ([3d33b5b](https://github.com/tmac1973/haruspex/commit/3d33b5be4c45a64ffe201a0291963727d21558cc)), closes [#991](https://github.com/tmac1973/haruspex/issues/991)
* **music:** name the backend in music tool results ([#1324](https://github.com/tmac1973/haruspex/issues/1324)) ([df70765](https://github.com/tmac1973/haruspex/commit/df70765ec6dda9ef5bf48af5b94e690e2b73e156))
* **notebooks:** work through a checklist in Shell, with notes and sudo prompts ([#1359](https://github.com/tmac1973/haruspex/issues/1359)) ([ac5c09b](https://github.com/tmac1973/haruspex/commit/ac5c09b8043a235820b3d442249719ce36f64efb))
* **notebooks:** work through a table or a whole notebook in Shell ([#1365](https://github.com/tmac1973/haruspex/issues/1365)) ([0ec61d7](https://github.com/tmac1973/haruspex/commit/0ec61d7486411bb6d08e1f7e6046a368c7e389dd))
* **settings:** turn image, video and upscaler entries off without removing them ([#1326](https://github.com/tmac1973/haruspex/issues/1326)) ([f74126f](https://github.com/tmac1973/haruspex/commit/f74126f496db620aa2dd0bb6464ed4bf4202f4f1))
* **settings:** upscaler lists in Settings → Image and Video generation ([#1285](https://github.com/tmac1973/haruspex/issues/1285)) ([39790c7](https://github.com/tmac1973/haruspex/commit/39790c7e7674928fb2f0dbdec802e59e3addc346))
* **shell:** report memory-cap kills for background commands ([#1305](https://github.com/tmac1973/haruspex/issues/1305)) ([1b182d7](https://github.com/tmac1973/haruspex/commit/1b182d7c701440ace6c226de652be38701f9fa08)), closes [#391](https://github.com/tmac1973/haruspex/issues/391)
* **speech:** per-line voices for a scene's game lines ([#1319](https://github.com/tmac1973/haruspex/issues/1319)) ([075f352](https://github.com/tmac1973/haruspex/commit/075f352fdad8d897def05e0f1bf92bdd37114a13)), closes [#774](https://github.com/tmac1973/haruspex/issues/774)
* **ui:** one right-click menu for every list row ([#1286](https://github.com/tmac1973/haruspex/issues/1286)) ([6116cc0](https://github.com/tmac1973/haruspex/commit/6116cc0abc8e8c9b20a47afdf2c7c360f962ae2b))
* **video-sequence:** sections start from a still or from the prompt ([#1328](https://github.com/tmac1973/haruspex/issues/1328)) ([e4ff33e](https://github.com/tmac1973/haruspex/commit/e4ff33e7c4f892f2101e51a0bb962a9898587076))
* **video-sequence:** show the stills question as thumbnails and a viewer button ([#1283](https://github.com/tmac1973/haruspex/issues/1283)) ([63ffb45](https://github.com/tmac1973/haruspex/commit/63ffb456449b6aaffd3006033a1caed97d8de4bb))
* **videogen:** add OpenRouter as a video backend ([#1316](https://github.com/tmac1973/haruspex/issues/1316)) ([8ed4867](https://github.com/tmac1973/haruspex/commit/8ed48676c6c0c585f6604bb5cfc1965b7588d25d))
* **video:** reference pictures, and pass a refused clip to the next model ([#1334](https://github.com/tmac1973/haruspex/issues/1334)) ([534ef13](https://github.com/tmac1973/haruspex/commit/534ef139e721fd6f3d63725c3ca14b1ebe2fde8f))


### Bug Fixes

* **3d:** free each sheet's WebGL context when check_3d is done with it ([#1315](https://github.com/tmac1973/haruspex/issues/1315)) ([e8ee0c8](https://github.com/tmac1973/haruspex/commit/e8ee0c8e46a083297423065b21c6d67b405e6414)), closes [#996](https://github.com/tmac1973/haruspex/issues/996)
* **agent:** aim a round's recalls at 65% of the window, not the 70% trigger ([#1306](https://github.com/tmac1973/haruspex/issues/1306)) ([0ce39ca](https://github.com/tmac1973/haruspex/commit/0ce39ca49c81a0aac4719d937a9b2bd0041658af)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **agent:** cap how much one round of recall_result hands back ([#1301](https://github.com/tmac1973/haruspex/issues/1301)) ([1496119](https://github.com/tmac1973/haruspex/commit/149611927d2a84b856fd352307befc53313818ff)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **agent:** drop a round of tool calls whole, never half of it ([#1291](https://github.com/tmac1973/haruspex/issues/1291)) ([3b7c525](https://github.com/tmac1973/haruspex/commit/3b7c5257c773087d416dbf54c89a611a3c82112b)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **agent:** forceFit removes older messages before it cuts the system prompt ([#1308](https://github.com/tmac1973/haruspex/issues/1308)) ([2f612c0](https://github.com/tmac1973/haruspex/commit/2f612c097663fc916a4a0bc358ef333aa33595c5)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **agent:** forceFit's cuts keep a recall_result id ([#1309](https://github.com/tmac1973/haruspex/issues/1309)) ([f83c7ea](https://github.com/tmac1973/haruspex/commit/f83c7eaea578d810b1484a29ef00a43b7b883257)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **agent:** four tool problems from the 2026-11-26 model feedback ([#1318](https://github.com/tmac1973/haruspex/issues/1318)) ([5046d72](https://github.com/tmac1973/haruspex/commit/5046d72f675d1dfc8cda785070cfc7139bc8add6)), closes [#1317](https://github.com/tmac1973/haruspex/issues/1317)
* **agent:** keep recalled and tiny results through a trim, and say the room left ([#1312](https://github.com/tmac1973/haruspex/issues/1312)) ([6021a8c](https://github.com/tmac1973/haruspex/commit/6021a8c50a1df26ac222450b8129597e8d4a3c82)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **agent:** log prompt-cache hits from cached_tokens, not only timings ([#1293](https://github.com/tmac1973/haruspex/issues/1293)) ([d5b1ff4](https://github.com/tmac1973/haruspex/commit/d5b1ff4feca4102cf77961185ce46c336d7e03b9)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **agent:** recall_result reads lines, in pages sized to the room left ([#1304](https://github.com/tmac1973/haruspex/issues/1304)) ([93d595c](https://github.com/tmac1973/haruspex/commit/93d595ce98e02209046a6a2ac22acfaff63d525e)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **agent:** reserve an eighth of the window for a reply, not the whole cap ([#1295](https://github.com/tmac1973/haruspex/issues/1295)) ([6a25f96](https://github.com/tmac1973/haruspex/commit/6a25f96e6ab143ced3b4d21758cf51c9fd33bb46)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **agent:** size each round's recall budget from the room left ([#1302](https://github.com/tmac1973/haruspex/issues/1302)) ([564cca5](https://github.com/tmac1973/haruspex/commit/564cca5a6e315f7f6fb8c2a4b15ecb8efd40e7a8)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **agent:** trim before the send, from 70% of the window down to 55% ([#1298](https://github.com/tmac1973/haruspex/issues/1298)) ([f4cff82](https://github.com/tmac1973/haruspex/commit/f4cff82ea7cf004df590a738e1b19403300b3269)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* audit quick wins for logging, gitignore and copied helpers ([#1382](https://github.com/tmac1973/haruspex/issues/1382)) ([3a5abe7](https://github.com/tmac1973/haruspex/commit/3a5abe715d72e638e29e10f5ac4b03772c07b393))
* **build:** give Windows test binaries the Common Controls v6 manifest ([#1400](https://github.com/tmac1973/haruspex/issues/1400)) ([1853f8a](https://github.com/tmac1973/haruspex/commit/1853f8ad7a257e24504309d416f9c376f2cee339))
* **chat:** leave recall_result pairs out of the tool results kept for the next turn ([#1357](https://github.com/tmac1973/haruspex/issues/1357)) ([73ce34c](https://github.com/tmac1973/haruspex/commit/73ce34c6e2ac5862ba145a270c37f61b35381497))
* **code:** keep step pictures in the image cache, not the thread ([#1336](https://github.com/tmac1973/haruspex/issues/1336)) ([e204d1c](https://github.com/tmac1973/haruspex/commit/e204d1cb4581da2ac083e478e9df988284875ec1))
* **deps:** pdfmake 0.3.15, pyodide 314.0.8, and in-range updates ([#1378](https://github.com/tmac1973/haruspex/issues/1378)) ([106405f](https://github.com/tmac1973/haruspex/commit/106405f39dded054fc6c595254632f2da10f14f6))
* **email:** queue overlapping review drafts instead of refusing the second ([#1387](https://github.com/tmac1973/haruspex/issues/1387)) ([80ab9a6](https://github.com/tmac1973/haruspex/commit/80ab9a6dda7bc95dc543b054c142dfa7b693f0e4))
* **image:** lock the bundled sd-server to the app with a per-run key ([#1342](https://github.com/tmac1973/haruspex/issues/1342)) ([edadd9f](https://github.com/tmac1973/haruspex/commit/edadd9f8b4717b3685aa58b81263f44022b17e42))
* **image:** send toolchest and Lemonade upscalers an RGB picture; say a named model is turned off ([#1355](https://github.com/tmac1973/haruspex/issues/1355)) ([95d2b01](https://github.com/tmac1973/haruspex/commit/95d2b012718ead5024182fa1dc7f27d845023690))
* **inference:** give each model its own lane on a server that runs one instance per model ([#1329](https://github.com/tmac1973/haruspex/issues/1329)) ([5a4074b](https://github.com/tmac1973/haruspex/commit/5a4074b3b89ae3c282729852b7b29153080ade83))
* **inference:** keep the status badge on the backend Settings uses ([#1297](https://github.com/tmac1973/haruspex/issues/1297)) ([7fedd36](https://github.com/tmac1973/haruspex/commit/7fedd360b85c30d6dc437c6c1c328735b98ffd0d))
* **jobs:** keep the notebook a run made when the editor saves the job ([#1362](https://github.com/tmac1973/haruspex/issues/1362)) ([9b05583](https://github.com/tmac1973/haruspex/commit/9b055831ba5bef2c4afef2412359cf26af9203ea))
* **jobs:** match an audit's findings to its notebook rows again ([#1401](https://github.com/tmac1973/haruspex/issues/1401)) ([833b714](https://github.com/tmac1973/haruspex/commit/833b714c59bdd2ff4666ae16c5d1009eb79fe1cc))
* **log:** blank credentials in the App log, on stderr and in the viewer ([#1393](https://github.com/tmac1973/haruspex/issues/1393)) ([5ac33ab](https://github.com/tmac1973/haruspex/commit/5ac33ab01a5104f3a06045a962c5c9c5e45daeb1))
* **log:** redact every key:value pair in a word, and leave token counts ([#1294](https://github.com/tmac1973/haruspex/issues/1294)) ([5607893](https://github.com/tmac1973/haruspex/commit/5607893de731201f2156c71b8146a9c3d84365b4)), closes [#1022](https://github.com/tmac1973/haruspex/issues/1022)
* **notebooks:** keep ';' in row updates and refuse CSV rows split by a comma ([#1354](https://github.com/tmac1973/haruspex/issues/1354)) ([821659e](https://github.com/tmac1973/haruspex/commit/821659e0f98262249aeec6e13b9e05db42a2bc7a)), closes [#1353](https://github.com/tmac1973/haruspex/issues/1353)
* **notebooks:** keep notebook tools out of job turns in lean mode ([#1364](https://github.com/tmac1973/haruspex/issues/1364)) ([0f8fe71](https://github.com/tmac1973/haruspex/commit/0f8fe717cec7936b721f5b51a1ac200436b4f1ca))
* **notebooks:** refresh the Notebooks tab for changes made in a detached window ([#1367](https://github.com/tmac1973/haruspex/issues/1367)) ([f4af32d](https://github.com/tmac1973/haruspex/commit/f4af32d48c5961840138dc895ebcb1dab9f237cf))
* **notebooks:** say a save from job output came from that job run ([#1351](https://github.com/tmac1973/haruspex/issues/1351)) ([d998554](https://github.com/tmac1973/haruspex/commit/d998554f553b4587af98f2df0c1c34673d9c9289))
* **notebooks:** say how to read the rest of a long card in the outline ([#1361](https://github.com/tmac1973/haruspex/issues/1361)) ([2b00c3c](https://github.com/tmac1973/haruspex/commit/2b00c3c216400c5f97c3b37f1bd7019df2b511d9))
* **notebooks:** skip sites that are down for now in the link check; banner shows each broken link ([#1340](https://github.com/tmac1973/haruspex/issues/1340)) ([f3f34ab](https://github.com/tmac1973/haruspex/commit/f3f34ab45d7631293fcdd408aea0dd6b6aeee317))
* **remote:** send job-run events for every run going now, not only the one in view ([#1332](https://github.com/tmac1973/haruspex/issues/1332)) ([28ddafe](https://github.com/tmac1973/haruspex/commit/28ddafe71a848bd1d3f0d0d5b79e5a55cbd6bf9e))
* **save:** copy videos and songs from the cache in Rust, past the 10 MB write cap ([#1320](https://github.com/tmac1973/haruspex/issues/1320)) ([2832814](https://github.com/tmac1973/haruspex/commit/283281475afcaffd0fce312571d01b7abfc9f5e8))
* **save:** save_generated saves a video clip made earlier ([#1323](https://github.com/tmac1973/haruspex/issues/1323)) ([bdeaa58](https://github.com/tmac1973/haruspex/commit/bdeaa587570e3e3193a4c5d86742e60ef362fc16)), closes [#1321](https://github.com/tmac1973/haruspex/issues/1321)
* **secrets:** check a setting's password ref is of its own kind ([#1388](https://github.com/tmac1973/haruspex/issues/1388)) ([fe70179](https://github.com/tmac1973/haruspex/commit/fe70179709c0cb53fffb4aa7e7a10bf69a1ac801))
* **security:** close redaction gaps and tidy secret files ([#1373](https://github.com/tmac1973/haruspex/issues/1373)) ([78a3c2b](https://github.com/tmac1973/haruspex/commit/78a3c2bd784db9d8cf2e2b687f2ea6e853f467ff))
* **security:** keep secrets, processes, pairing and mail from windows that run no agent turn ([#1396](https://github.com/tmac1973/haruspex/issues/1396)) ([47a75cd](https://github.com/tmac1973/haruspex/commit/47a75cd4ad25900083f560e00224939be8dc8182))
* **server:** give llama-server ten minutes to load, not one ([#1299](https://github.com/tmac1973/haruspex/issues/1299)) ([126c5f6](https://github.com/tmac1973/haruspex/commit/126c5f6268a54f148f2cf5b52fd3d7846f31ca89))
* **settings:** a picked saved server brings its own key, even none ([#1389](https://github.com/tmac1973/haruspex/issues/1389)) ([ef9e0dd](https://github.com/tmac1973/haruspex/commit/ef9e0dd15a3ae30408f130ce0864a1a78b015ecd))
* **settings:** one scroll bar for the pane, not two on top of each other ([#1339](https://github.com/tmac1973/haruspex/issues/1339)) ([f5857d7](https://github.com/tmac1973/haruspex/commit/f5857d7da9fb67c0f39835a86c7b7c4fa1459fab))
* **skills:** name the upscalers in an image skill's Set up now ([#1346](https://github.com/tmac1973/haruspex/issues/1346)) ([7208f28](https://github.com/tmac1973/haruspex/commit/7208f284ee45a6b18a40d966431aa1e8c41b0022)), closes [#1343](https://github.com/tmac1973/haruspex/issues/1343)
* **slides:** larger chart text in portrait decks ([#831](https://github.com/tmac1973/haruspex/issues/831)) ([#1303](https://github.com/tmac1973/haruspex/issues/1303)) ([2cc4387](https://github.com/tmac1973/haruspex/commit/2cc43879cd6b522cacb90ebe05dad6b559c4eb07))
* **tts:** drop punctuation-only sentences that end koko's stream ([#1310](https://github.com/tmac1973/haruspex/issues/1310)) ([8313086](https://github.com/tmac1973/haruspex/commit/8313086001f5e9a6fc7b796246c71da1e9f31051))
* **video-sequence:** keep the spec's style out of speaking sections ([#1335](https://github.com/tmac1973/haruspex/issues/1335)) ([07bc432](https://github.com/tmac1973/haruspex/commit/07bc432db92a6eb4485f8d92962cd77a17def95e))
* **video:** prune only a project's own backups ([#1366](https://github.com/tmac1973/haruspex/issues/1366)) ([7e05682](https://github.com/tmac1973/haruspex/commit/7e056821cc1a6371564d6100f09cbd00649f1a93))
* **video:** say near-silent clips are near-silent when their gain is at its cap ([#1347](https://github.com/tmac1973/haruspex/issues/1347)) ([e9071e2](https://github.com/tmac1973/haruspex/commit/e9071e22f1afae9a632a78b2546ad9df17600520)), closes [#1344](https://github.com/tmac1973/haruspex/issues/1344)


### Code Refactoring

* follow the project's own helpers for clones, locks and errors ([#1374](https://github.com/tmac1973/haruspex/issues/1374)) ([da270a8](https://github.com/tmac1973/haruspex/commit/da270a83fb109ca2fded7f9f296dbc3627c571aa))
* one atomic file write and one home_dir in the Rust helpers ([#1383](https://github.com/tmac1973/haruspex/issues/1383)) ([cd56992](https://github.com/tmac1973/haruspex/commit/cd5699200923f2acc23bf0d4f523f180831317f5))
* one formatTokens, one relative-path rule, one test flush; no sleeps in engine tests ([#1395](https://github.com/tmac1973/haruspex/issues/1395)) ([422a727](https://github.com/tmac1973/haruspex/commit/422a7271a7fad40e0a5a1c0219e20aa7a32f6975))
* one PNG decode and encode for the image tools; the out-of-order test proves the order ([#1398](https://github.com/tmac1973/haruspex/issues/1398)) ([b0bd5f3](https://github.com/tmac1973/haruspex/commit/b0bd5f3fb5be1fa9c52f39bd148da6e1a7d5a94e))
* one working-folder file helper for the job pipelines ([#1385](https://github.com/tmac1973/haruspex/issues/1385)) ([6bede32](https://github.com/tmac1973/haruspex/commit/6bede3243977e409612d43e99fac87eb1606eb0b))
* persist gains forgetItem and JSON helpers; two stores stop skipping it ([#1386](https://github.com/tmac1973/haruspex/issues/1386)) ([a308f8f](https://github.com/tmac1973/haruspex/commit/a308f8f1d349e29cb9476a7bf0a62f0d27fb8abf))
* remove duplicated code from the audit ([#1375](https://github.com/tmac1973/haruspex/issues/1375)) ([078b33f](https://github.com/tmac1973/haruspex/commit/078b33f15f47ad295cbe4f539e097388412d6edc))
* share OpenRouter URL, model-list and picture-byte helpers ([#1384](https://github.com/tmac1973/haruspex/issues/1384)) ([19a4b1e](https://github.com/tmac1973/haruspex/commit/19a4b1eaf242ab39d04ea4224d7277a96096d934))


### Documentation

* **plan:** archive the completed plans ([#1363](https://github.com/tmac1973/haruspex/issues/1363)) ([e90a9aa](https://github.com/tmac1973/haruspex/commit/e90a9aacc26a0dcb3b20c8366b690ee56b53fc1e))

## [0.2.25](https://github.com/tmac1973/haruspex/compare/v0.2.24...v0.2.25) (2026-11-26)


### Features

* **cameras:** save the current position as a preset from chat ([#1248](https://github.com/tmac1973/haruspex/issues/1248)) ([9c861a2](https://github.com/tmac1973/haruspex/commit/9c861a2c2c16442e0ccf8be2458068ba7d2cbf04))
* **chat:** edit a message and retry an answer ([#1261](https://github.com/tmac1973/haruspex/issues/1261)) ([0a22904](https://github.com/tmac1973/haruspex/commit/0a2290483eaf7f6d56e0ac92961caa5979dc3c77))
* **code:** 3d delegate — hand 3D assets to a chosen model, replacing specialists ([#1252](https://github.com/tmac1973/haruspex/issues/1252)) ([1a5b15b](https://github.com/tmac1973/haruspex/commit/1a5b15bdea0504534fca508661c7d0aabb921cdc))
* **code:** pick a 3D delegate model per session from Extras ([#1256](https://github.com/tmac1973/haruspex/issues/1256)) ([f97259c](https://github.com/tmac1973/haruspex/commit/f97259caadeebfeaf1a101f5553e05a14ad9c134))
* **code:** pick None (and Settings) as tabs in the 3D delegate picker ([#1263](https://github.com/tmac1973/haruspex/issues/1263)) ([e208353](https://github.com/tmac1973/haruspex/commit/e2083530e25729b2182a73a7ea7f29b9b1805475))
* **code:** rewind to here — cut a session back in place and put back its file edits ([#1260](https://github.com/tmac1973/haruspex/issues/1260)) ([7412dda](https://github.com/tmac1973/haruspex/commit/7412ddafb5ba8284934b7946f3a182f777fad4b7))
* **code:** run delegate_3d in the background by default, and hold its files while it works ([#1262](https://github.com/tmac1973/haruspex/issues/1262)) ([71ccb24](https://github.com/tmac1973/haruspex/commit/71ccb243cb0f8982ac299c4106391f99d1c799d9))
* email and print from chat and notebooks ([#1233](https://github.com/tmac1973/haruspex/issues/1233)) ([8b83dd5](https://github.com/tmac1973/haruspex/commit/8b83dd50d2f2bad3ac4dee95875d5bd0e1e4297e))
* **email:** read sent, drafts and trash with email_list_recent ([#1247](https://github.com/tmac1973/haruspex/issues/1247)) ([dee569f](https://github.com/tmac1973/haruspex/commit/dee569f4755707edbfec866d102d1615acd2f4c7)), closes [#1242](https://github.com/tmac1973/haruspex/issues/1242)
* **email:** send html mail with pictures and attachments, and let email_compose attach files ([#1235](https://github.com/tmac1973/haruspex/issues/1235)) ([3d68fb0](https://github.com/tmac1973/haruspex/commit/3d68fb0913de1b5b4fbf84ac79be24503dd6583e))
* **email:** suggest contacts in To and Cc, and let email_compose take a name ([#1237](https://github.com/tmac1973/haruspex/issues/1237)) ([791ee32](https://github.com/tmac1973/haruspex/commit/791ee3286293e70df22f329a0f25c84b0ff39538))
* **logs:** copy one chat's debug lines, and one pretty entry ([#1259](https://github.com/tmac1973/haruspex/issues/1259)) ([07747ca](https://github.com/tmac1973/haruspex/commit/07747ca7fdbdec9c7d75d0c96219597aedf8d2bf))
* **media:** decode av1 with dav1d and write webm with libvpx and opus ([#1243](https://github.com/tmac1973/haruspex/issues/1243)) ([0675660](https://github.com/tmac1973/haruspex/commit/0675660e8feb68d6bd33292dd03c25327801f5d8))
* **notebooks:** add a notebooks tab for notes, tables and python ([#1228](https://github.com/tmac1973/haruspex/issues/1228)) ([b74fe99](https://github.com/tmac1973/haruspex/commit/b74fe99e1f5777aeec6f947d632d0331d9aaf8fb))
* **notebooks:** back up every notebook to one file and restore from it ([#1231](https://github.com/tmac1973/haruspex/issues/1231)) ([043effb](https://github.com/tmac1973/haruspex/commit/043effb6f4b0a76a6167bfb325fdee824106fb2f))
* **notebooks:** file a notebook or card as a GitHub issue, or add it to one ([#1238](https://github.com/tmac1973/haruspex/issues/1238)) ([1dc6d91](https://github.com/tmac1973/haruspex/commit/1dc6d91e511244839e8dfbfad92c34acb9f0dfab))
* video models list with ComfyUI as a video backend ([#1225](https://github.com/tmac1973/haruspex/issues/1225)) ([f6cc445](https://github.com/tmac1973/haruspex/commit/f6cc445f5c7684a7420e69087b2f2b2e45e86621))
* **video-sequence:** make a missing episode folder, and step through stills ([#1223](https://github.com/tmac1973/haruspex/issues/1223)) ([6e6ff37](https://github.com/tmac1973/haruspex/commit/6e6ff37e61c4cd8d10ba025df4f86bd31006d1b8))
* **video:** upscale clips with llama-toolchest's video upscalers ([#1239](https://github.com/tmac1973/haruspex/issues/1239)) ([13c6c99](https://github.com/tmac1973/haruspex/commit/13c6c99ecb9784a8cfa127ff54aaefab3ff38202))


### Bug Fixes

* **3d:** let the delegate picker save an OpenRouter model ([#1253](https://github.com/tmac1973/haruspex/issues/1253)) ([301431a](https://github.com/tmac1973/haruspex/commit/301431a74d23bbbd834ec2976665bd8891e10bc3))
* **agent:** no file-write push lean mode can't meet, honest save lines, proxy-aware fetch errors, rewrite cap across names, polytonic greek ([#1249](https://github.com/tmac1973/haruspex/issues/1249)) ([5b01729](https://github.com/tmac1973/haruspex/commit/5b01729d5bf74eb1bf7d059bebc78d8e6c627ebd))
* **agent:** stop the empty Continue loop, and scale the 3D delegate's response cap ([#1258](https://github.com/tmac1973/haruspex/issues/1258)) ([4abc9a5](https://github.com/tmac1973/haruspex/commit/4abc9a556f253b87aa494bbac9301bfd2209eac3))
* **chat:** keep a name a chat was given before its first message ([#1272](https://github.com/tmac1973/haruspex/issues/1272)) ([9fa84f9](https://github.com/tmac1973/haruspex/commit/9fa84f9db418d8f5425a67ae427b0f7e1c2ebcbd)), closes [#1271](https://github.com/tmac1973/haruspex/issues/1271)
* **chat:** only push a file write when the request makes a file, not when it names a pdf ([#1241](https://github.com/tmac1973/haruspex/issues/1241)) ([7a4bc61](https://github.com/tmac1973/haruspex/commit/7a4bc61dd0d61cdb72f0a048cbb0729e97df0719))
* **chat:** show the busy dot on the chat tab while a conversation works ([#1255](https://github.com/tmac1973/haruspex/issues/1255)) ([7568f07](https://github.com/tmac1973/haruspex/commit/7568f07d055a7c2d1d9ebc60bfd00d3a63ef7c92))
* **code:** show delegate_3d's subtask card while it runs ([#1254](https://github.com/tmac1973/haruspex/issues/1254)) ([5c1ac3c](https://github.com/tmac1973/haruspex/commit/5c1ac3cd2c4a48d233283182ed764f9acd09ea1b))
* **code:** stream the 3D delegate, retry a provider-error reply, and load the glTF validator in the app ([#1265](https://github.com/tmac1973/haruspex/issues/1265)) ([42fb61e](https://github.com/tmac1973/haruspex/commit/42fb61e7f42939cb59634ce0b43fa8168e71fd2c))
* **code:** tell the main model not to wait on delegate_3d just to report it ([#1266](https://github.com/tmac1973/haruspex/issues/1266)) ([2823d42](https://github.com/tmac1973/haruspex/commit/2823d42fb8cbb268a672ca6ee0c5925763dc3c0d))
* **documents:** a rewrite that keeps most of its lines is a revision ([#1277](https://github.com/tmac1973/haruspex/issues/1277)) ([0d2daf1](https://github.com/tmac1973/haruspex/commit/0d2daf1b2d62273f4573db808f91417fe590a9d0)), closes [#1276](https://github.com/tmac1973/haruspex/issues/1276)
* **email:** dark text in the Review email preview whatever the theme ([#1236](https://github.com/tmac1973/haruspex/issues/1236)) ([6c3ff3e](https://github.com/tmac1973/haruspex/commit/6c3ff3e9fc56d6dbb7a82de74edaf213c71fb339))
* **jobs:** let home card jobs use free parallel slots, say "waiting for model" ([#1257](https://github.com/tmac1973/haruspex/issues/1257)) ([ddfcd19](https://github.com/tmac1973/haruspex/commit/ddfcd1972da4162103e31f3a81d47fc09bbf4d50))
* **notebooks:** a card drag no longer drops its id into text fields ([#1275](https://github.com/tmac1973/haruspex/issues/1275)) ([a3db3ed](https://github.com/tmac1973/haruspex/commit/a3db3ede25fc845433cfc1e20c2caf414bf240b5))
* **notebooks:** drag auto-scroll found the wrong scroller ([#1274](https://github.com/tmac1973/haruspex/issues/1274)) ([926d15e](https://github.com/tmac1973/haruspex/commit/926d15ef2be71dfcd1dba4847d6c6d5506e8f01f))
* **notebooks:** give notebook chat its own step limit, and stop the wrap-up claiming unsaved changes ([#1234](https://github.com/tmac1973/haruspex/issues/1234)) ([1a48b9d](https://github.com/tmac1973/haruspex/commit/1a48b9db021dc754fbe438e2029de9ebaba5d8d2))
* **notebooks:** let the chat panel give way in a narrow window ([#1281](https://github.com/tmac1973/haruspex/issues/1281)) ([9ec1504](https://github.com/tmac1973/haruspex/commit/9ec15041f07dc95eb5cf763476b9ef91f4326625))
* **notebooks:** scroll the list while dragging a card near its edge ([#1273](https://github.com/tmac1973/haruspex/issues/1273)) ([8d0ada9](https://github.com/tmac1973/haruspex/commit/8d0ada9d4e9114eafdf1d812bb592bef3cdec266))
* **sandbox:** mute matplotlib's float x/y deprecation warning ([#1264](https://github.com/tmac1973/haruspex/issues/1264)) ([2bfa368](https://github.com/tmac1973/haruspex/commit/2bfa3685c477fda9831f42556dbed9b238e429fd))
* **sandbox:** restore Python sessions from saved steps, load packages quietly ([#1270](https://github.com/tmac1973/haruspex/issues/1270)) ([6144d1d](https://github.com/tmac1973/haruspex/commit/6144d1d6cc4ffeea8828551e93fc865594cbd767))
* **sandbox:** restore without side effects, save failed runs' files, honest retries and timeouts ([#1267](https://github.com/tmac1973/haruspex/issues/1267)) ([60231f5](https://github.com/tmac1973/haruspex/commit/60231f55f295da67aaead43e16820dbba0ef1b0c))
* surface comfyui node errors, skip models that can't start, and stop empty feedback reports ([#1246](https://github.com/tmac1973/haruspex/issues/1246)) ([feb7cc5](https://github.com/tmac1973/haruspex/commit/feb7cc5f0f1b9bdcc095fb860b421970278dc4ec)), closes [#1242](https://github.com/tmac1973/haruspex/issues/1242)
* **video:** convert a clip for upscaling at a constant frame rate ([#1279](https://github.com/tmac1973/haruspex/issues/1279)) ([be9b101](https://github.com/tmac1973/haruspex/commit/be9b101324e962c3c874247198244af9355a6046))
* **videogen:** tell the model each video model's longest clip, and plan LTX clips in steps of 8 ([#1226](https://github.com/tmac1973/haruspex/issues/1226)) ([5e56f37](https://github.com/tmac1973/haruspex/commit/5e56f37166d68a21bf58286f1db5a95c8397bde1))
* **video:** pass on comfyui's own error, decode clips in tiles, probe video models added over the api ([#1251](https://github.com/tmac1973/haruspex/issues/1251)) ([726dd34](https://github.com/tmac1973/haruspex/commit/726dd347e6dcad35992f81f784fef6a0e95a1727))
* **web:** skip ddg ads, proxy browser search, clearer fetch errors, page titles and links, json fields ([#1250](https://github.com/tmac1973/haruspex/issues/1250)) ([ec329b5](https://github.com/tmac1973/haruspex/commit/ec329b5d1846a7c12db7a704ddb0ba5d123a6f62))


### Performance Improvements

* **sandbox:** lean worker boot, side-effect-free import check, offline bokeh ([#1269](https://github.com/tmac1973/haruspex/issues/1269)) ([2f09eb6](https://github.com/tmac1973/haruspex/commit/2f09eb6597804532cf02d8ae03619af2f7dede40)), closes [#1268](https://github.com/tmac1973/haruspex/issues/1268)


### Code Refactoring

* **image:** remove the single-backend image settings ([#1221](https://github.com/tmac1973/haruspex/issues/1221)) ([8fa1e08](https://github.com/tmac1973/haruspex/commit/8fa1e08f87191b93f68854e20afda6f8631312d2))


### Documentation

* **plan:** 3d delegate, replacing specialists ([#1245](https://github.com/tmac1973/haruspex/issues/1245)) ([56d3bca](https://github.com/tmac1973/haruspex/commit/56d3bca902f54850cdf4b63ef54e0f0368f290b3))

## [0.2.24](https://github.com/tmac1973/haruspex/compare/v0.2.23...v0.2.24) (2026-11-24)


### Features

* **camera:** judge camera entries, check rooms against a reference, and email alerts ([#1154](https://github.com/tmac1973/haruspex/issues/1154)) ([a3afa26](https://github.com/tmac1973/haruspex/commit/a3afa26fe46d81fc4af9fa9e5df2bdde1f40764a))
* **db:** store research-by-email requests ([#1161](https://github.com/tmac1973/haruspex/issues/1161)) ([cb32edd](https://github.com/tmac1973/haruspex/commit/cb32edde3528e7e46196135ee26adc756c28054f))
* **desktop:** keep running in the tray and start at login ([#1166](https://github.com/tmac1973/haruspex/issues/1166)) ([46ac895](https://github.com/tmac1973/haruspex/commit/46ac8956830fcc4b383c13a3a5a90a3677598406))
* **editor:** stream media over loopback, a video tab, renders play in place ([#1189](https://github.com/tmac1973/haruspex/issues/1189)) ([535d75e](https://github.com/tmac1973/haruspex/commit/535d75ea38220912a9c79d8b1617c09da797ac29)), closes [#755](https://github.com/tmac1973/haruspex/issues/755)
* **editor:** word-timed transcript viewer with an edit list ([#1190](https://github.com/tmac1973/haruspex/issues/1190)) ([463e8b4](https://github.com/tmac1973/haruspex/commit/463e8b45ae1346a9c3d9cca224262bccc89a15e6))
* **email:** make the research claim-move a lock between computers ([#1171](https://github.com/tmac1973/haruspex/issues/1171)) ([667ab68](https://github.com/tmac1973/haruspex/commit/667ab6861419a66a76bf256023f7789fda3845b6)), closes [#1164](https://github.com/tmac1973/haruspex/issues/1164)
* **email:** scan the inbox for request emails, check Sent and move messages ([#1159](https://github.com/tmac1973/haruspex/issues/1159)) ([31853b3](https://github.com/tmac1973/haruspex/commit/31853b3b13540d8b501669380f979388be8a6e89))
* **email:** send threaded HTML replies to the account's own address ([#1160](https://github.com/tmac1973/haruspex/issues/1160)) ([3411bae](https://github.com/tmac1973/haruspex/commit/3411bae818beb5198175d56250e33cbc32a7103b))
* **email:** watch inboxes with IMAP IDLE for research requests ([#1165](https://github.com/tmac1973/haruspex/issues/1165)) ([6c814ed](https://github.com/tmac1973/haruspex/commit/6c814ed1082da284370ac69751b448f018c13bb4))
* **home:** add an Email requests card for research by email ([#1163](https://github.com/tmac1973/haruspex/issues/1163)) ([2ff3391](https://github.com/tmac1973/haruspex/commit/2ff33919cee05b39c75055a7a7c0410499d1b4d5))
* **jobs:** answer research-by-email requests as they arrive ([#1169](https://github.com/tmac1973/haruspex/issues/1169)) ([4afffe1](https://github.com/tmac1973/haruspex/commit/4afffe1647231801fc7aecfd869b05050b4f438c))
* **jobs:** let Chat and the Code tab propose a job ([#1170](https://github.com/tmac1973/haruspex/issues/1170)) ([32a74a9](https://github.com/tmac1973/haruspex/commit/32a74a96d89468402f908532fb0188dd12b2eadf)), closes [#1168](https://github.com/tmac1973/haruspex/issues/1168)
* **jobs:** research requests sent by email and reply in the thread ([#1162](https://github.com/tmac1973/haruspex/issues/1162)) ([62ae0c4](https://github.com/tmac1973/haruspex/commit/62ae0c4944739e34f87dd93592bfbd5997df51f4))
* **jobs:** setting for which job runs keep the computer awake ([#1198](https://github.com/tmac1973/haruspex/issues/1198)) ([12d7236](https://github.com/tmac1973/haruspex/commit/12d72365adc896fc4dba776d3b361ebbe60df262))
* **jobs:** video sequence generation with clip chaining and resume ([#1182](https://github.com/tmac1973/haruspex/issues/1182)) ([5bc55f5](https://github.com/tmac1973/haruspex/commit/5bc55f5a86e09a84c79eab142cce701c153b79ca))
* **jobs:** Video sequence job — interview and a validated spec ([#1180](https://github.com/tmac1973/haruspex/issues/1180)) ([5e1f4d1](https://github.com/tmac1973/haruspex/commit/5e1f4d1a581e5f7c31f1fe2a9e15df237ee17b30))
* **jobs:** Video sequence keyframe stills ([#1181](https://github.com/tmac1973/haruspex/issues/1181)) ([629b960](https://github.com/tmac1973/haruspex/commit/629b960bb72d3750dbaee590d71c192806764b95))
* **jobs:** video sequence sound, assembly, render and report ([#1184](https://github.com/tmac1973/haruspex/issues/1184)) ([033420e](https://github.com/tmac1973/haruspex/commit/033420ece77e35d841a71fbfaf75d96e90d82ac1))
* **jobs:** video sequence vision checks on seams and drift ([#1183](https://github.com/tmac1973/haruspex/issues/1183)) ([f933418](https://github.com/tmac1973/haruspex/commit/f9334183bbc48a1d34165591c3006fb3b15b30e1))
* **sequence:** spec types, validation, clip plan and run estimate ([#1179](https://github.com/tmac1973/haruspex/issues/1179)) ([6aeee71](https://github.com/tmac1973/haruspex/commit/6aeee71c697dc2517c53ebff42798349849c3751))
* **skills:** fix-speech applies transcript edits with a saved voice ([#1192](https://github.com/tmac1973/haruspex/issues/1192)) ([dca9fcf](https://github.com/tmac1973/haruspex/commit/dca9fcf5977481ccb00867157098dea67e6787f9))
* **skills:** save-my-voice, clean-up-talk and make-sequence, and saved voices in narrate ([#1195](https://github.com/tmac1973/haruspex/issues/1195)) ([d8a4f0e](https://github.com/tmac1973/haruspex/commit/d8a4f0ea4b4ad85aef2cfc8232a50bda0741dffb)), closes [#1188](https://github.com/tmac1973/haruspex/issues/1188)
* **speech:** llama.cpp /tts speech engine and consent-gated saved voices ([#1187](https://github.com/tmac1973/haruspex/issues/1187)) ([d8df078](https://github.com/tmac1973/haruspex/commit/d8df07890eafbda5dc1f5f94bcfbc1db8c60e597))
* **speech:** word-level timestamps and transcribe any audio file ([#1186](https://github.com/tmac1973/haruspex/issues/1186)) ([834b91d](https://github.com/tmac1973/haruspex/commit/834b91d699c18fa0a162143199cf57fcfce19f56))
* **ui:** name the step-limit setting when a turn stops at its limit ([#1149](https://github.com/tmac1973/haruspex/issues/1149)) ([e2f5ec1](https://github.com/tmac1973/haruspex/commit/e2f5ec18c464e2009d16fdf7b964e3e9ea3a2083))
* **video:** bundle melt and add shotcut projects ([#1141](https://github.com/tmac1973/haruspex/issues/1141)) ([5202e0b](https://github.com/tmac1973/haruspex/commit/5202e0b0d9e37b616dc5c83c801c6b183d279991))
* **video:** full-size stills, end_image for generated clips, report clip sound ([#1172](https://github.com/tmac1973/haruspex/issues/1172)) ([722d64e](https://github.com/tmac1973/haruspex/commit/722d64e8f8f976722cb8facf8a37d8a33c26f24a))
* **video:** gain over a range of a clip's sound, and hold frames ([#1175](https://github.com/tmac1973/haruspex/issues/1175)) ([373805c](https://github.com/tmac1973/haruspex/commit/373805cc703af9de45896d7fc32c70ca05d5228f))
* **video:** per-clip fit and crop, frame-accurate trims, 720p24 format ([#1174](https://github.com/tmac1973/haruspex/issues/1174)) ([9867819](https://github.com/tmac1973/haruspex/commit/98678190ee32c3956eda74f24046147ccca99bfb))
* **video:** place a voiceover or music bed under the picture with video_cut's audio ([#1150](https://github.com/tmac1973/haruspex/issues/1150)) ([f0ecc1f](https://github.com/tmac1973/haruspex/commit/f0ecc1f7692af16ed7016a7b05ab359088a800f0)), closes [#1147](https://github.com/tmac1973/haruspex/issues/1147)
* **video:** play a main-track clip faster or slower ([#1176](https://github.com/tmac1973/haruspex/issues/1176)) ([42f01a1](https://github.com/tmac1973/haruspex/commit/42f01a19b6f466bab1a1c915b835d31e0c9000c3))
* **video:** speaking clips with Wan2.2 S2V in generate_video ([#1193](https://github.com/tmac1973/haruspex/issues/1193)) ([e09fd30](https://github.com/tmac1973/haruspex/commit/e09fd30e8fef3d1cb194d04e072a24564b2bf277))
* **video:** speaking sections in the Video sequence job ([#1194](https://github.com/tmac1973/haruspex/issues/1194)) ([8467e08](https://github.com/tmac1973/haruspex/commit/8467e080c42ff3f3dd3edf6c8f208ee83a98e4f1))


### Bug Fixes

* audit quick wins ([#1203](https://github.com/tmac1973/haruspex/issues/1203)) ([7f76706](https://github.com/tmac1973/haruspex/commit/7f76706508cf07c5d2416efce51e702601d58034))
* **background:** quote the Linux autostart entry and point it at the current AppImage ([#1217](https://github.com/tmac1973/haruspex/issues/1217)) ([78dbde8](https://github.com/tmac1973/haruspex/commit/78dbde83c0de66ba84477a31206caec733ea5ecb))
* **camera:** room checks tolerate a slightly shifted home, and pictures open larger ([#1156](https://github.com/tmac1973/haruspex/issues/1156)) ([8a7e9fe](https://github.com/tmac1973/haruspex/commit/8a7e9feee20c96a01c19f4ee212e1fecb5785611))
* clippy and the melt tests on the Windows runner ([#1211](https://github.com/tmac1973/haruspex/issues/1211)) ([5306ce8](https://github.com/tmac1973/haruspex/commit/5306ce811a5451e201603fb806297db45b2c8e3f))
* consistency items from the audit ([#1205](https://github.com/tmac1973/haruspex/issues/1205)) ([4fe7ed3](https://github.com/tmac1973/haruspex/commit/4fe7ed3c0c4214b9a004b984dad3af9440bb5060))
* **deps:** pin wdio back to 10.1 so stable distro node can build ([#1213](https://github.com/tmac1973/haruspex/issues/1213)) ([32bd2ff](https://github.com/tmac1973/haruspex/commit/32bd2ff8a6bcb1b85efd5448e43ac87338636da6))
* **deps:** update lettre, cookie and url for RustSec advisories ([#1201](https://github.com/tmac1973/haruspex/issues/1201)) ([281bd6c](https://github.com/tmac1973/haruspex/commit/281bd6c042a75d58416ee7c06dc339979ec8e7ba))
* **dev:** make dev fetches the media bundle with fetch-media.sh ([#1142](https://github.com/tmac1973/haruspex/issues/1142)) ([b890bb8](https://github.com/tmac1973/haruspex/commit/b890bb888271216d298d36dcb0fa4c042b4e8c1a))
* first-launch instance id, and test harness gaps from the release test ([#1216](https://github.com/tmac1973/haruspex/issues/1216)) ([f6fe6b3](https://github.com/tmac1973/haruspex/commit/f6fe6b32d530d244984fbb5399fa161d81818687))
* **jobs:** a newer draft replaces an untouched one without asking ([#1220](https://github.com/tmac1973/haruspex/issues/1220)) ([235ded8](https://github.com/tmac1973/haruspex/commit/235ded8b93b9b4e3decc9759a51fc6a09b84c4eb))
* **jobs:** wait for a video model that can't start, and match the project's frame rate ([#1185](https://github.com/tmac1973/haruspex/issues/1185)) ([7caeadf](https://github.com/tmac1973/haruspex/commit/7caeadfe11e1e593462d73190dceb4f99820a359))
* **mcp:** stop a second launch reaping the first one's live servers ([#1140](https://github.com/tmac1973/haruspex/issues/1140)) ([23e1349](https://github.com/tmac1973/haruspex/commit/23e13493e22d2db81bdd6f278410a9f327dec2c2))
* **memory:** check for the embedding model at startup ([#1191](https://github.com/tmac1973/haruspex/issues/1191)) ([284d407](https://github.com/tmac1973/haruspex/commit/284d40718d58bb7127da98e5763dfb82bc06382f))
* **pages:** deploy in its own job so it finds the uploaded artifact ([#1218](https://github.com/tmac1973/haruspex/issues/1218)) ([426d5b0](https://github.com/tmac1973/haruspex/commit/426d5b02692fe75fb447871838915c598f22a511))
* **remote:** settings.get marks its secret fields instead of guessing ([#1207](https://github.com/tmac1973/haruspex/issues/1207)) ([42999e7](https://github.com/tmac1973/haruspex/commit/42999e7a7dc812fa96fc240de75e28640ddf43f9))
* **settings:** say what the speech engine and saved voices are for ([#1199](https://github.com/tmac1973/haruspex/issues/1199)) ([e55a67c](https://github.com/tmac1973/haruspex/commit/e55a67c60b351d4e30b95d88b73eed5aa3deeca8))
* **skills:** save-my-voice trusts the consent question ([#1196](https://github.com/tmac1973/haruspex/issues/1196)) ([4b7e7e5](https://github.com/tmac1973/haruspex/commit/4b7e7e5f3776b05c63b37f6d034b6a416383745d))
* **skills:** write and read AGENTS.md in a project folder that isn't a git repo ([#1155](https://github.com/tmac1973/haruspex/issues/1155)) ([fc0a5b9](https://github.com/tmac1973/haruspex/commit/fc0a5b990009398c7d1e29b1d8095e74bb0bbb61))
* **speech:** join a word whisper gives in pieces ([#1197](https://github.com/tmac1973/haruspex/issues/1197)) ([435f977](https://github.com/tmac1973/haruspex/commit/435f9776ae2e6817ada7618b8c711a4f8d6bc463))
* **tasks:** label task notices, and hold them after a stop or the turn limit ([#1148](https://github.com/tmac1973/haruspex/issues/1148)) ([f53425b](https://github.com/tmac1973/haruspex/commit/f53425beacf3c5135b7d0e5ef6e33b0bfcd3311f))
* **video:** refuse a thumbnail title instead of ignoring it ([#1152](https://github.com/tmac1973/haruspex/issues/1152)) ([1e60a44](https://github.com/tmac1973/haruspex/commit/1e60a447ec32c18a1686efd5c9060cb23b908fe1)), closes [#1147](https://github.com/tmac1973/haruspex/issues/1147)
* **video:** set Kdenlive in the two ignored real-tools tests ([#1219](https://github.com/tmac1973/haruspex/issues/1219)) ([ff0f2ea](https://github.com/tmac1973/haruspex/commit/ff0f2ea1c1c97d0c1b75504c8fce8edc93dc9370)), closes [#1178](https://github.com/tmac1973/haruspex/issues/1178)


### Code Refactoring

* shared helpers from the [#1202](https://github.com/tmac1973/haruspex/issues/1202) audit ([#1204](https://github.com/tmac1973/haruspex/issues/1204)) ([73fca84](https://github.com/tmac1973/haruspex/commit/73fca841953e19768437643289bf59d304c29a92))


### Documentation

* add a Things you can do showcase to the website ([#1209](https://github.com/tmac1973/haruspex/issues/1209)) ([392dbe0](https://github.com/tmac1973/haruspex/commit/392dbe01d74015bdbae2533e650b478023c19635))
* **plan:** camera alerts plan for judging events, room checks and email alerts ([#1146](https://github.com/tmac1973/haruspex/issues/1146)) ([082c9a7](https://github.com/tmac1973/haruspex/commit/082c9a79a87eb511dc6d163ee1e1d22a4fb4e7c7))
* **plan:** long generated videos and speech replacement ([#1167](https://github.com/tmac1973/haruspex/issues/1167)) ([b5c1518](https://github.com/tmac1973/haruspex/commit/b5c15187446034f7fed9638adad0d757abddea49))
* **plan:** research by email ([#1158](https://github.com/tmac1973/haruspex/issues/1158)) ([5b13117](https://github.com/tmac1973/haruspex/commit/5b13117c912557a4526de73969345c6090ea5d04))
* **plan:** video sequence follow-ups the plan PR missed ([#1177](https://github.com/tmac1973/haruspex/issues/1177)) ([695b9fb](https://github.com/tmac1973/haruspex/commit/695b9fb4eba95ef1a633fcf48d38456bdc3cb900))

## [0.2.23](https://github.com/tmac1973/haruspex/compare/v0.2.22...v0.2.23) (2026-11-20)


### Bug Fixes

* **code:** preview window clipped under app zoom; reopen button on show_preview steps ([#1137](https://github.com/tmac1973/haruspex/issues/1137)) ([48f565c](https://github.com/tmac1973/haruspex/commit/48f565c454f4852d6072c1a2d292df7076c00b28))
* **music:** give a song the model wrote as a plain link a player ([#1138](https://github.com/tmac1973/haruspex/issues/1138)) ([faa18ef](https://github.com/tmac1973/haruspex/commit/faa18efc8a6933983c5b494413865fe8b847b823))

## [0.2.22](https://github.com/tmac1973/haruspex/compare/v0.2.21...v0.2.22) (2026-11-20)


### Bug Fixes

* **build:** patch espeak-ng's __has_include_next tests for MSVC 19.52 ([#1135](https://github.com/tmac1973/haruspex/issues/1135)) ([9df8808](https://github.com/tmac1973/haruspex/commit/9df880894ace5a0005bb60ef5aae43bcb9603128))

## [0.2.21](https://github.com/tmac1973/haruspex/compare/v0.2.20...v0.2.21) (2026-11-20)


### Bug Fixes

* **code:** hide chat usage and model name in the window header on the Code tab ([#1131](https://github.com/tmac1973/haruspex/issues/1131)) ([a53f492](https://github.com/tmac1973/haruspex/commit/a53f492cfa8ad85b6b64e29f726c6bde9448d0b8))
* **mcp:** keep SystemRoot for MCP servers on Windows, so they start ([#1132](https://github.com/tmac1973/haruspex/issues/1132)) ([f2199b4](https://github.com/tmac1973/haruspex/commit/f2199b4b92b9352e1d05bd992132d0f7482bfcde))
* **mcp:** run npm by a plain path on Windows, so npm installs work ([#1128](https://github.com/tmac1973/haruspex/issues/1128)) ([5ba07a8](https://github.com/tmac1973/haruspex/commit/5ba07a8686e94bd293dda6a14aed95c3f798a104))
* **mcp:** start MCP servers, npm and uv without a console window on Windows ([#1133](https://github.com/tmac1973/haruspex/issues/1133)) ([a33a7fa](https://github.com/tmac1973/haruspex/commit/a33a7fa0da87c70ccc359b0da6bd50562411ad42))
* **shell:** load the bash hook in WSL tabs on installed Windows builds ([#1130](https://github.com/tmac1973/haruspex/issues/1130)) ([42e20cc](https://github.com/tmac1973/haruspex/commit/42e20cca0c7bc0754d6b1d3d62dd58fbda391036))

## [0.2.20](https://github.com/tmac1973/haruspex/compare/v0.2.19...v0.2.20) (2026-11-19)


### Features

* **code:** web preview window for mockups the agent writes ([#1124](https://github.com/tmac1973/haruspex/issues/1124)) ([b4de9b6](https://github.com/tmac1973/haruspex/commit/b4de9b6cfa060cee16d1d40f4933dfcb74e9d05a))


### Bug Fixes

* **build:** stop llama.cpp fetching its web UI, which broke every release build ([#1126](https://github.com/tmac1973/haruspex/issues/1126)) ([4edeb8e](https://github.com/tmac1973/haruspex/commit/4edeb8ef44f4d569477da88e796d0c4656a9fa8d))

## [0.2.19](https://github.com/tmac1973/haruspex/compare/v0.2.18...v0.2.19) (2026-11-18)


### Features

* **chat:** search, select and delete conversations, and colour other computers' sessions ([#1114](https://github.com/tmac1973/haruspex/issues/1114)) ([2d259ac](https://github.com/tmac1973/haruspex/commit/2d259ac91ade3fcc90e222a23cebde77f39e2ec9))
* **mcp:** open a localhost page in the Playwright browser without asking ([#1110](https://github.com/tmac1973/haruspex/issues/1110)) ([e632940](https://github.com/tmac1973/haruspex/commit/e6329406089f65fa2e433119b3e583d42c651fc8))
* **owner:** give each install an instance id and name, and time each listed session ([#1094](https://github.com/tmac1973/haruspex/issues/1094)) ([2aefe9b](https://github.com/tmac1973/haruspex/commit/2aefe9b4b72f15b99a73ec0aeb1dfb6ff0c746b3))
* **peers:** add a pinned-certificate client for another Haruspex's owner API ([#1095](https://github.com/tmac1973/haruspex/issues/1095)) ([a5b9f27](https://github.com/tmac1973/haruspex/commit/a5b9f27a517e6652335764f7c2892a8c417347e6))
* **peers:** add Other computers to Settings → Remote control, behind a build flag ([#1098](https://github.com/tmac1973/haruspex/issues/1098)) ([369faf1](https://github.com/tmac1973/haruspex/commit/369faf1d5f940622722d138906152686945b9f1b))
* **peers:** advertise and find other Haruspex computers over mDNS ([#1097](https://github.com/tmac1973/haruspex/issues/1097)) ([1389fef](https://github.com/tmac1973/haruspex/commit/1389fefb51c630719dec31fdb9a210e3f178bc96))
* **peers:** answer another computer's prompts in this app's dialogs ([#1105](https://github.com/tmac1973/haruspex/issues/1105)) ([5b89bb7](https://github.com/tmac1973/haruspex/commit/5b89bb7d4ec2819ff423089aebedf0d9c6c2a63d))
* **peers:** keep an event stream per trusted peer and its last-known lists ([#1096](https://github.com/tmac1973/haruspex/issues/1096)) ([5b492f0](https://github.com/tmac1973/haruspex/commit/5b492f0bf7323a6452f6b0def303e56564c3aada))
* **peers:** mirror each trusted computer's sessions and chats in the frontend ([#1100](https://github.com/tmac1973/haruspex/issues/1100)) ([edf25c1](https://github.com/tmac1973/haruspex/commit/edf25c1cc9592735979cb9ebc90232de08f5b81c))
* **peers:** show and carry on another computer's chats in Chat ([#1104](https://github.com/tmac1973/haruspex/issues/1104)) ([8d07365](https://github.com/tmac1973/haruspex/commit/8d07365cce9e299a1f02b7ae3dfbdf785363ea2a))
* **peers:** show and drive another computer's Code sessions in the Code tab ([#1102](https://github.com/tmac1973/haruspex/issues/1102)) ([717628b](https://github.com/tmac1973/haruspex/commit/717628b3dc14888f9b082070c332bdbfca5461e4))
* **peers:** use your other computers' sessions and chats from this one ([#1081](https://github.com/tmac1973/haruspex/issues/1081)) ([#1107](https://github.com/tmac1973/haruspex/issues/1107)) ([ed5363a](https://github.com/tmac1973/haruspex/commit/ed5363a170bedb23d69520807a17db32fd86737d))
* **voice:** constant listening for dictation from the mic button ([#1118](https://github.com/tmac1973/haruspex/issues/1118)) ([dc2756c](https://github.com/tmac1973/haruspex/commit/dc2756c7b0022756b95ef1b7a7f5c77af36b5a6f))


### Bug Fixes

* **code:** drop the computer's colour from Code tabs, where it read as the active tab ([#1115](https://github.com/tmac1973/haruspex/issues/1115)) ([16cbe07](https://github.com/tmac1973/haruspex/commit/16cbe076c53999ecfbdd1af0d3402fb31d531113))
* **code:** let the agent see images and Playwright screenshots, and keep 3D pages off the CPU ([#1109](https://github.com/tmac1973/haruspex/issues/1109)) ([4346600](https://github.com/tmac1973/haruspex/commit/43466000f78fc3ee161e5ec1df1f1e8092eda689))
* **code:** tell a worktree fork its source folder, so inherited paths don't pull it back ([#1120](https://github.com/tmac1973/haruspex/issues/1120)) ([740fd0a](https://github.com/tmac1973/haruspex/commit/740fd0a5244923141cae7624caccac8683a995c8))
* **deps:** hold webdriverio and [@wdio](https://github.com/wdio) at 10.1 so npm ci works on Fedora's node ([#1112](https://github.com/tmac1973/haruspex/issues/1112)) ([4f5375e](https://github.com/tmac1973/haruspex/commit/4f5375efb4ddd6b751ed8cfbae944e1159e04040))
* **dev:** fetch the ffmpeg sidecars in make dev ([#1113](https://github.com/tmac1973/haruspex/issues/1113)) ([ee8e41a](https://github.com/tmac1973/haruspex/commit/ee8e41a0a9ac9b47dfb185cf07e48d941a7e7596))
* **tools:** act on four model reports on file edits, repeat writes, outside paths and compaction ([#1117](https://github.com/tmac1973/haruspex/issues/1117)) ([d563e2e](https://github.com/tmac1973/haruspex/commit/d563e2ed2c31fcb49b0cd0f5f3258524fdbd418f)), closes [#1116](https://github.com/tmac1973/haruspex/issues/1116)
* **ui:** stop images being dragged out of the window ([#1111](https://github.com/tmac1973/haruspex/issues/1111)) ([1ee8834](https://github.com/tmac1973/haruspex/commit/1ee8834e5ce8e97cf522ab4ba3955dde435aacc0))
* **voice:** make "delete that" the undo phrase for constant listening ([#1121](https://github.com/tmac1973/haruspex/issues/1121)) ([511327f](https://github.com/tmac1973/haruspex/commit/511327f593868d7d3c6b1bf61c8ebbaab23e8931))


### Code Refactoring

* **chat:** read the Chat view through a ChatSource interface ([#1103](https://github.com/tmac1973/haruspex/issues/1103)) ([9cc35bf](https://github.com/tmac1973/haruspex/commit/9cc35bfea35a66729a17164db455a508cd39bb86))
* **code:** type the Code pane against a CodeSessionView interface ([#1101](https://github.com/tmac1973/haruspex/issues/1101)) ([a0e4bfd](https://github.com/tmac1973/haruspex/commit/a0e4bfd1046e5334453112b4563f0adfe27c9838))
* **web:** move the event-mirror core into #lib/engine/client.svelte.ts ([#1099](https://github.com/tmac1973/haruspex/issues/1099)) ([fbf0d4b](https://github.com/tmac1973/haruspex/commit/fbf0d4bb03c1358f5d37f1dc2875ff61debf7781))

## [0.2.18](https://github.com/tmac1973/haruspex/compare/v0.2.17...v0.2.18) (2026-11-17)


### Features

* **camera:** let the assistant look, listen and turn cameras, and keep a camera log ([#1084](https://github.com/tmac1973/haruspex/issues/1084)) ([8dbee12](https://github.com/tmac1973/haruspex/commit/8dbee120eb4922ea0367f6b93c7e4c8c5989e8d5))
* **documents:** a PDF's page size, style, title and contents ([#1060](https://github.com/tmac1973/haruspex/issues/1060)) ([#1066](https://github.com/tmac1973/haruspex/issues/1066)) ([9868a32](https://github.com/tmac1973/haruspex/commit/9868a3246768f3ca041be80e462ade698ad0ffe5))
* **documents:** build PDFs with pdfmake: Unicode text, real markdown and page numbers ([#1060](https://github.com/tmac1973/haruspex/issues/1060)) ([#1061](https://github.com/tmac1973/haruspex/issues/1061)) ([4620f43](https://github.com/tmac1973/haruspex/commit/4620f43a600b028087d7bcfccc68fc292cce7381))
* **documents:** build Word and LibreOffice files from the parsed markdown ([#1068](https://github.com/tmac1973/haruspex/issues/1068)) ([#1071](https://github.com/tmac1973/haruspex/issues/1071)) ([85e0417](https://github.com/tmac1973/haruspex/commit/85e04174fb98d41fb6c6dae9c17071599ea2ea45))
* **documents:** show the model its PDF, and keep headings off a page's foot ([#1060](https://github.com/tmac1973/haruspex/issues/1060)) ([#1064](https://github.com/tmac1973/haruspex/issues/1064)) ([fcb9550](https://github.com/tmac1973/haruspex/commit/fcb95502d3fa8f8098dd34db7b1a6bfa15bc70a1))
* **documents:** turn a PDF's page for a wide table, or refuse it with a budget ([#1060](https://github.com/tmac1973/haruspex/issues/1060)) ([#1069](https://github.com/tmac1973/haruspex/issues/1069)) ([f879e82](https://github.com/tmac1973/haruspex/commit/f879e8201a79b6fee8a81b0d69effa2c86792973))
* **viewer:** name a model's rig, skinned or rigid, in the 3D viewer's bar ([#1057](https://github.com/tmac1973/haruspex/issues/1057)) ([9bae7f8](https://github.com/tmac1973/haruspex/commit/9bae7f87ebc3ae43835f1197fd2e74e5c4bee158))


### Bug Fixes

* **api:** pin a reasoning thread to the OpenRouter provider that signed it ([#1052](https://github.com/tmac1973/haruspex/issues/1052)) ([b803235](https://github.com/tmac1973/haruspex/commit/b8032359cce932decfa3df09a391391154777b1b))
* **api:** resend with fewer pictures when a server caps them per request ([#1053](https://github.com/tmac1973/haruspex/issues/1053)) ([#1054](https://github.com/tmac1973/haruspex/issues/1054)) ([62fea6d](https://github.com/tmac1973/haruspex/commit/62fea6d4c784e1f5ff1c42dbdbccbae9980aeb6a))
* **check_3d:** bring in the 3d_model_checker_mcp trial fixes ([#1063](https://github.com/tmac1973/haruspex/issues/1063)) ([#1070](https://github.com/tmac1973/haruspex/issues/1070)) ([abfba32](https://github.com/tmac1973/haruspex/commit/abfba3281c2709d5b9b87dfe7f1414c747561d51))
* **check_3d:** let the model and the spec say which clips loop and fly ([#1058](https://github.com/tmac1973/haruspex/issues/1058)) ([#1059](https://github.com/tmac1973/haruspex/issues/1059)) ([ad7ce0a](https://github.com/tmac1973/haruspex/commit/ad7ce0a26ee9e8af6e263d79de9d4f330bb88cc7))
* **code:** open a link to a top-level file instead of a 404 ([#1075](https://github.com/tmac1973/haruspex/issues/1075)) ([f43a5ea](https://github.com/tmac1973/haruspex/commit/f43a5ea2eddc25eb73a32ffed5ce29fe3e51a79c))
* **code:** open file links in the transcript instead of a 404 ([#1050](https://github.com/tmac1973/haruspex/issues/1050)) ([2d710bd](https://github.com/tmac1973/haruspex/commit/2d710bd99c261a750c1dcdfac10fd53392de1058))
* **documents:** build PDFs and office files in the Code tab, and refuse them in fs_write_text ([#1087](https://github.com/tmac1973/haruspex/issues/1087)) ([#1090](https://github.com/tmac1973/haruspex/issues/1090)) ([1989778](https://github.com/tmac1973/haruspex/commit/1989778c8d8490d41b3b8e3ffae75d09db1f40e1))
* **documents:** size office table columns, and let a reworded opening revise a PDF ([#1076](https://github.com/tmac1973/haruspex/issues/1076)) ([a9369c2](https://github.com/tmac1973/haruspex/commit/a9369c201828bb9bedb0df9f944b5a031274e50c))
* **run_command:** clear a line fish rejected so the next command runs on its own ([#1077](https://github.com/tmac1973/haruspex/issues/1077)) ([#1078](https://github.com/tmac1973/haruspex/issues/1078)) ([d600f92](https://github.com/tmac1973/haruspex/commit/d600f92333f3f67922a04d7d903d3565147203f7))
* **run_command:** print PowerShell objects before the exit line ([#1086](https://github.com/tmac1973/haruspex/issues/1086)) ([#1089](https://github.com/tmac1973/haruspex/issues/1089)) ([6132cd5](https://github.com/tmac1973/haruspex/commit/6132cd517ebd5396f78d5a870135629f712080c8))
* **search:** stop sending the model to reddit, and say so when reddit blocks a fetch ([#1067](https://github.com/tmac1973/haruspex/issues/1067)) ([91ba2b2](https://github.com/tmac1973/haruspex/commit/91ba2b281884f7e84f1c254a8b7fb599339471f1)), closes [#799](https://github.com/tmac1973/haruspex/issues/799)
* **tools:** honest answers for the [#1055](https://github.com/tmac1973/haruspex/issues/1055) check_3d, delegate and video reports ([#1056](https://github.com/tmac1973/haruspex/issues/1056)) ([d092ff4](https://github.com/tmac1973/haruspex/commit/d092ff4f1cde5d44b8cd483f89c06e439c121b7f))


### Code Refactoring

* **3d:** keep the 3D core free of the app's imports ([#1063](https://github.com/tmac1973/haruspex/issues/1063)) ([#1065](https://github.com/tmac1973/haruspex/issues/1065)) ([b48442f](https://github.com/tmac1973/haruspex/commit/b48442f93d2854e9044ca496b90198cb739d22af))


### Documentation

* **plan:** plan syncing with your other Haruspex computers ([#1081](https://github.com/tmac1973/haruspex/issues/1081)) ([#1083](https://github.com/tmac1973/haruspex/issues/1083)) ([c789830](https://github.com/tmac1973/haruspex/commit/c7898305dc473c3ff445fca455369a96aa669d59))

## [0.2.17](https://github.com/tmac1973/haruspex/compare/v0.2.16...v0.2.17) (2026-11-08)


### Features

* **fs-tools:** fs_delete and fs_move for files the agent made ([#1042](https://github.com/tmac1973/haruspex/issues/1042)) ([ff763a4](https://github.com/tmac1973/haruspex/commit/ff763a459515a3c729b89220fcb58ebc0daed2bf))
* **header:** the status badge opens Settings → Inference ([#1034](https://github.com/tmac1973/haruspex/issues/1034)) ([4f95460](https://github.com/tmac1973/haruspex/commit/4f954601635efcf739078c681bc760a9a2927d73))
* **inference:** check at startup that the remote model is still there ([#1037](https://github.com/tmac1973/haruspex/issues/1037)) ([c22d811](https://github.com/tmac1973/haruspex/commit/c22d811f2e0f5c9631d7b40ca87735fc96e767af))


### Bug Fixes

* **3d:** clearer ask_specialist and check_3d answers for the [#1032](https://github.com/tmac1973/haruspex/issues/1032) argument reports ([#1035](https://github.com/tmac1973/haruspex/issues/1035)) ([dd2920c](https://github.com/tmac1973/haruspex/commit/dd2920c34515d21a334a12b1409ec26fe766b45e))
* **3d:** knee checks on mesh-only joints, a verifiable travel message ([#1032](https://github.com/tmac1973/haruspex/issues/1032)) ([#1040](https://github.com/tmac1973/haruspex/issues/1040)) ([551f509](https://github.com/tmac1973/haruspex/commit/551f509d9c87fcbcaef850204c86485d471e0e9c))
* **code-tab:** offer fs_delete and fs_move in Code sessions ([#1046](https://github.com/tmac1973/haruspex/issues/1046)) ([#1047](https://github.com/tmac1973/haruspex/issues/1047)) ([7ef1380](https://github.com/tmac1973/haruspex/commit/7ef138013af07f40a0f889cb018d31fd8daae4f2))
* **fs-tools:** clearer fs tool errors and fewer false feedback reports ([#1032](https://github.com/tmac1973/haruspex/issues/1032)) ([#1039](https://github.com/tmac1973/haruspex/issues/1039)) ([8466566](https://github.com/tmac1973/haruspex/commit/8466566293486a67111523956ef67eaee8e8b63e))
* **fs-tools:** jobs' own writes tracked, a trash fallback, PDF page counts ([#1043](https://github.com/tmac1973/haruspex/issues/1043)) ([#1044](https://github.com/tmac1973/haruspex/issues/1044)) ([2b91ca1](https://github.com/tmac1973/haruspex/commit/2b91ca164ee262ab5f12c3fdbe831041d1e0db93))
* **media-tools:** honest image search, attached audio, toolchest setup errors ([#1032](https://github.com/tmac1973/haruspex/issues/1032)) ([#1041](https://github.com/tmac1973/haruspex/issues/1041)) ([ca786b9](https://github.com/tmac1973/haruspex/commit/ca786b9d5ba48553e2e9e5f3d5056ae476e89875))
* **tools:** honest answers for the [#1032](https://github.com/tmac1973/haruspex/issues/1032) fs, python and image reports ([#1036](https://github.com/tmac1973/haruspex/issues/1036)) ([2763fce](https://github.com/tmac1973/haruspex/commit/2763fcee721e1e57a71ca3d3ecff03a24f20eeff))
* **video:** back up and restore projects on shares that refuse chmod ([#1033](https://github.com/tmac1973/haruspex/issues/1033)) ([888a7bd](https://github.com/tmac1973/haruspex/commit/888a7bd01518578604550ae626a61abd3b7da193))

## [0.2.16](https://github.com/tmac1973/haruspex/compare/v0.2.15...v0.2.16) (2026-11-06)


### Features

* **3d:** draw calls, unnamed materials, facing, spec height and a close-up view in check_3d ([#989](https://github.com/tmac1973/haruspex/issues/989)) ([7ae5383](https://github.com/tmac1973/haruspex/commit/7ae53838b6afd13e2c672c82197fb93c0cdf8574))
* **3d:** loops keep their speed across the seam, one-shots start and end at rest, key density notes ([#988](https://github.com/tmac1973/haruspex/issues/988)) ([d55a599](https://github.com/tmac1973/haruspex/commit/d55a5995632a7295255baf801ab31f6cac5200c8))
* **3d:** planner rigs with a moving pelvis, feet and hands ([#992](https://github.com/tmac1973/haruspex/issues/992)) ([7684e8d](https://github.com/tmac1973/haruspex/commit/7684e8d34af1ed711448aa460c89b68c8fdf6790))
* **3d:** validate every GLB with the Khronos glTF validator, clamp vertex colours ([#981](https://github.com/tmac1973/haruspex/issues/981)) ([99c40d8](https://github.com/tmac1973/haruspex/commit/99c40d88863575f9fb5e0daee94ed918e82787e9))
* **3d:** walks play in place: treadmill feet, root motion, loop seams and the hover gap in check_3d ([#987](https://github.com/tmac1973/haruspex/issues/987)) ([f53f9c9](https://github.com/tmac1973/haruspex/commit/f53f9c9c7212f5f857edf8a05c7b6355d6430cde))
* **code:** ask_specialist tool for the Code tab ([#929](https://github.com/tmac1973/haruspex/issues/929)) ([8641927](https://github.com/tmac1973/haruspex/commit/8641927727441db4a0a07058dd347e7fe2b771b6))
* **code:** count sub-agents' tokens and cost in the session total ([#968](https://github.com/tmac1973/haruspex/issues/968)) ([7175ded](https://github.com/tmac1973/haruspex/commit/7175dedde161b1b80bb8025413d235b127889dcf))
* **code:** keyword-ranked code chunks for a plain-words query ([#959](https://github.com/tmac1973/haruspex/issues/959)) ([b01b457](https://github.com/tmac1973/haruspex/commit/b01b457be272a8ba959eaab80d2b38576bec41a7))
* **code:** save turns as they go, per-session helpers, token and cost totals ([#963](https://github.com/tmac1973/haruspex/issues/963)) ([7d57af2](https://github.com/tmac1973/haruspex/commit/7d57af294712126970798e7c795aa9c55cc49d62))
* **code:** Specialists settings and per-session menu ([#932](https://github.com/tmac1973/haruspex/issues/932)) ([f510089](https://github.com/tmac1973/haruspex/commit/f51008954fd72e80d07837d608a2be59acd1a40e))
* **code:** store which specialists a Code session offers ([#927](https://github.com/tmac1973/haruspex/issues/927)) ([2bcff80](https://github.com/tmac1973/haruspex/commit/2bcff8098a843950db6febe2a699f2bbfae85ad2))
* **editor:** a file list for models and images, and an image viewer ([#984](https://github.com/tmac1973/haruspex/issues/984)) ([391cd29](https://github.com/tmac1973/haruspex/commit/391cd29e772f6292de398a982f99d367844d35e6))
* **editor:** a folder tree beside every tab, text files included ([#1002](https://github.com/tmac1973/haruspex/issues/1002)) ([cdd9c67](https://github.com/tmac1973/haruspex/commit/cdd9c672e5d4cf0c1dbe9d3be86da2ae43396fe7))
* **editor:** an audio viewer, with a waveform and the app's player ([#985](https://github.com/tmac1973/haruspex/issues/985)) ([1375f64](https://github.com/tmac1973/haruspex/commit/1375f647860e5c21be0dc2898174e76f116eec60))
* **editor:** drag an image around at 1:1 ([#1005](https://github.com/tmac1973/haruspex/issues/1005)) ([aba4bce](https://github.com/tmac1973/haruspex/commit/aba4bceae8232602e13ecb23a9b0f58c6f45ee8f))
* **editor:** drag the folder tree's edge to resize it ([#1004](https://github.com/tmac1973/haruspex/issues/1004)) ([c1601fe](https://github.com/tmac1973/haruspex/commit/c1601fe4e4f7388e5df90e8c04dbfce89877c6aa))
* **editor:** open a .glb file in a 3D view ([#937](https://github.com/tmac1973/haruspex/issues/937)) ([d4020d9](https://github.com/tmac1973/haruspex/commit/d4020d9dec6e5dfe69aded03a8197378a0f3482b))
* **editor:** open any .glb or folder of models in the 3D viewer ([#982](https://github.com/tmac1973/haruspex/issues/982)) ([e58ea04](https://github.com/tmac1973/haruspex/commit/e58ea04123b5643fe551ec6835f5d38031b56fd9))
* **editor:** the 3D view plays one animation at a time, picked from a menu ([#945](https://github.com/tmac1973/haruspex/issues/945)) ([442bc17](https://github.com/tmac1973/haruspex/commit/442bc17395226434279d63c86d7d184ac659a09d))
* **helpers:** a helper can carry its own settings ([#957](https://github.com/tmac1973/haruspex/issues/957)) ([5b66027](https://github.com/tmac1973/haruspex/commit/5b66027f0f82595b447a7946ec8e343507ee96d0))
* **helpers:** check_3d checks animation clips and shows one moving ([#948](https://github.com/tmac1973/haruspex/issues/948)) ([95368c0](https://github.com/tmac1973/haruspex/commit/95368c04a1540831d9100a1586645d4144d2f608))
* **helpers:** code helpers, starting with check_3d ([#944](https://github.com/tmac1973/haruspex/issues/944)) ([a71d369](https://github.com/tmac1973/haruspex/commit/a71d369f9dc82a0ed7772d0a6802843c786e2753))
* **helpers:** motion checks name the key pose and keep the agent checking ([#950](https://github.com/tmac1973/haruspex/issues/950)) ([43606e7](https://github.com/tmac1973/haruspex/commit/43606e7edc12afdc80376aba3a5281bc47f7d3d7))
* **helpers:** optional reranker for the Search helper ([#964](https://github.com/tmac1973/haruspex/issues/964)) ([f232394](https://github.com/tmac1973/haruspex/commit/f2323941dd2f5bcec10cc7aed55a7128485b3dad)), closes [#951](https://github.com/tmac1973/haruspex/issues/951)
* **helpers:** search first only when the Search helper has a reranker ([#1023](https://github.com/tmac1973/haruspex/issues/1023)) ([0a1e2a3](https://github.com/tmac1973/haruspex/commit/0a1e2a33d3c134cf9a8e50d6bee1abfce6596e6a))
* **helpers:** Search helper, keyword-ranked code snippets from a plain-words question ([#962](https://github.com/tmac1973/haruspex/issues/962)) ([b606191](https://github.com/tmac1973/haruspex/commit/b60619197f0202f116f58927a0c8fda9eb4dcb16)), closes [#951](https://github.com/tmac1973/haruspex/issues/951)
* **helpers:** with Search on, the Code prompt locates code with search_code first ([#967](https://github.com/tmac1973/haruspex/issues/967)) ([6cf6f85](https://github.com/tmac1973/haruspex/commit/6cf6f853fe4d2869f3b776cc4a8ed454ec6264ea)), closes [#951](https://github.com/tmac1973/haruspex/issues/951)
* **home:** add a Home tab with job and code session cards ([#912](https://github.com/tmac1973/haruspex/issues/912)) ([f48e878](https://github.com/tmac1973/haruspex/commit/f48e878d209cf00c3e53e6a25230e67bcdb48738))
* **home:** click an important email to read it ([#999](https://github.com/tmac1973/haruspex/issues/999)) ([1cfcf97](https://github.com/tmac1973/haruspex/commit/1cfcf976b45faa3305dad02b603961d3ab821371))
* **home:** GitHub card fed by the catalog's GitHub MCP server ([#941](https://github.com/tmac1973/haruspex/issues/941)) ([71aa077](https://github.com/tmac1973/haruspex/commit/71aa077b2baaf43a57b20e06239c7edc8745a069))
* **home:** highlight colour on card data, and a summary band ([#953](https://github.com/tmac1973/haruspex/issues/953)) ([9eb90e8](https://github.com/tmac1973/haruspex/commit/9eb90e8c26469b6751fa22184899488fcb07b35b))
* **home:** important emails card backed by an email digest job ([#928](https://github.com/tmac1973/haruspex/issues/928)) ([9435d69](https://github.com/tmac1973/haruspex/commit/9435d69d12076790d882a884e41269fedad3b0c5))
* **home:** let a digest card show a job you already have ([#1000](https://github.com/tmac1973/haruspex/issues/1000)) ([af6d1b8](https://github.com/tmac1973/haruspex/commit/af6d1b82ae6d772987762274d3a5caa79678a416))
* **home:** name the accounts an important emails card reads ([#995](https://github.com/tmac1973/haruspex/issues/995)) ([afb3597](https://github.com/tmac1973/haruspex/commit/afb3597b86f230ef419e2ab19e7e888a3ac968c7))
* **home:** news card backed by a feed digest job ([#935](https://github.com/tmac1973/haruspex/issues/935)) ([befa6c0](https://github.com/tmac1973/haruspex/commit/befa6c027037bd610ffdc7cc62b57969148e14f8))
* **home:** open, ask about and draft replies from Home cards ([#938](https://github.com/tmac1973/haruspex/issues/938)) ([52f1fe9](https://github.com/tmac1973/haruspex/commit/52f1fe9335d65c9b0c13787f06ef0c2ecb5992fb))
* **home:** packed cards with drag to move, Delete on email, one refresh icon ([#955](https://github.com/tmac1973/haruspex/issues/955)) ([21b26de](https://github.com/tmac1973/haruspex/commit/21b26de2a9f36bc7ec64dab4028cf3a3148da173))
* **home:** pin any job to Home and show its latest output ([#916](https://github.com/tmac1973/haruspex/issues/916)) ([dbc1277](https://github.com/tmac1973/haruspex/commit/dbc1277eb3068a146fe2b87961d666fc18dabd88))
* **home:** tint card headers, and a setting to hide the home tab ([#998](https://github.com/tmac1973/haruspex/issues/998)) ([0dcd933](https://github.com/tmac1973/haruspex/commit/0dcd933838b4c5d49897fbfaa6c87ef4b9f7314b))
* **home:** upcoming meetings and weather cards ([#933](https://github.com/tmac1973/haruspex/issues/933)) ([0e0cd1a](https://github.com/tmac1973/haruspex/commit/0e0cd1a20b20de45c466728c4805aadaeffcea33))
* **inference:** rerank client and a server's model list with capabilities ([#958](https://github.com/tmac1973/haruspex/issues/958)) ([ddb7f16](https://github.com/tmac1973/haruspex/commit/ddb7f166b1372e6fd9317f89977ee79f4c73bd24)), closes [#951](https://github.com/tmac1973/haruspex/issues/951)
* **jobs:** 3D models job with separate creation and animation models, wired into guided planning ([#973](https://github.com/tmac1973/haruspex/issues/973)) ([1a66ce9](https://github.com/tmac1973/haruspex/commit/1a66ce9bd94c9258e70a752232ddbc19522219c8))
* **jobs:** background inference priority and validated run results for Home cards ([#921](https://github.com/tmac1973/haruspex/issues/921)) ([801015a](https://github.com/tmac1973/haruspex/commit/801015ad37ab371018b9dcba7e82eecbbc0a103f))
* **jobs:** keep every 3D attempt and put the best one forward ([#978](https://github.com/tmac1973/haruspex/issues/978)) ([71f3a37](https://github.com/tmac1973/haruspex/commit/71f3a379a5c156948293d1e3508747d1fd6192c4))
* **jobs:** Noise colour switch in the 3D models job, off by default ([#980](https://github.com/tmac1973/haruspex/issues/980)) ([d860085](https://github.com/tmac1973/haruspex/commit/d86008530c78f7e98e1ede2f02d919f914d6a19c))
* **jobs:** run jobs side by side when their model has room ([#979](https://github.com/tmac1973/haruspex/issues/979)) ([ef76108](https://github.com/tmac1973/haruspex/commit/ef76108fdecc51542ceaa8dcfc388f558b997fdb))
* **mcp:** mark setup steps that rerun on update and versions that must not start ([#914](https://github.com/tmac1973/haruspex/issues/914)) ([2a9d3fa](https://github.com/tmac1973/haruspex/commit/2a9d3fa099e12ecd69750a95621c8a6db73d97e2))
* **mcp:** stage, swap and roll back a catalog server update ([#917](https://github.com/tmac1973/haruspex/issues/917)) ([a16a9d5](https://github.com/tmac1973/haruspex/commit/a16a9d5dd730ada41bd31629d43e6e2495258422))
* **mcp:** tell the user when a catalog server has an update or is blocked ([#922](https://github.com/tmac1973/haruspex/issues/922)) ([ffe067d](https://github.com/tmac1973/haruspex/commit/ffe067d88d0521da3591f88bf107b679d4f1a237))
* **mcp:** update a catalog server from its settings row ([#918](https://github.com/tmac1973/haruspex/issues/918)) ([77adec8](https://github.com/tmac1973/haruspex/commit/77adec8ef97ce271e21e6118fd2d9d2dc900c135))
* **remote:** read-only Home in the web client ([#940](https://github.com/tmac1973/haruspex/issues/940)) ([f1fb468](https://github.com/tmac1973/haruspex/commit/f1fb468f18ace84bafebe8706d87990340e30a3b))
* **remote:** the web client's Home gets the highlight colour and summary band ([#954](https://github.com/tmac1973/haruspex/issues/954)) ([9a40ad4](https://github.com/tmac1973/haruspex/commit/9a40ad458209e718b82ef20edb193e6618e6ef75))
* **settings:** give MCP servers their own section ([#910](https://github.com/tmac1973/haruspex/issues/910)) ([dcbfdcb](https://github.com/tmac1973/haruspex/commit/dcbfdcb235e49213e10ca2666f1190c2aa7daaf4))
* **settings:** ship third-party licence texts, under Settings → About → Licences ([#990](https://github.com/tmac1973/haruspex/issues/990)) ([8abadd6](https://github.com/tmac1973/haruspex/commit/8abadd64fa4e10deb0cf52c0caaf12f8976099d7))
* **specialists:** glb kind for 3D assets ([#934](https://github.com/tmac1973/haruspex/issues/934)) ([986ce2a](https://github.com/tmac1973/haruspex/commit/986ce2a4732b82aceb749a616e6268b5088f8a67))
* **specialists:** headless HTML runner and GLB preview ([#925](https://github.com/tmac1973/haruspex/issues/925)) ([6947c81](https://github.com/tmac1973/haruspex/commit/6947c81d1f27f44ca57e78df161757af98b358b0))
* **specialists:** kind registry, specialist entries and the specialist call ([#924](https://github.com/tmac1973/haruspex/issues/924)) ([9e42433](https://github.com/tmac1973/haruspex/commit/9e4243382defa3bda32b9f8743feb43bb43cf752))
* **specialists:** threejs kind for Three.js scenes ([#936](https://github.com/tmac1973/haruspex/issues/936)) ([acaf56d](https://github.com/tmac1973/haruspex/commit/acaf56d95e49021a3f438f9a2cbac8a0b69d28d7))


### Bug Fixes

* **3d:** check_3d points at an unpassed animation module beside the build module ([#993](https://github.com/tmac1973/haruspex/issues/993)) ([ac45ae4](https://github.com/tmac1973/haruspex/commit/ac45ae43a0df8e6c522db364a4a94bf13e263d6a))
* **code:** steering stays put; no transcript jitter while typing ([#939](https://github.com/tmac1973/haruspex/issues/939)) ([0e399d1](https://github.com/tmac1973/haruspex/commit/0e399d13cb74a6268551c28cb4a522b13a686338))
* **debug-log:** log each tool argument's type and size ([#905](https://github.com/tmac1973/haruspex/issues/905)) ([5040f8d](https://github.com/tmac1973/haruspex/commit/5040f8d45560130460a08863c3f06ed9d95f7f3a))
* **deps:** calamine 0.38 for RUSTSEC-2026-0436 and the unblocked updates ([#1018](https://github.com/tmac1973/haruspex/issues/1018)) ([9ab4748](https://github.com/tmac1973/haruspex/commit/9ab47487fe5d7c3097af75f51d2579bcb03466c9))
* **deps:** playwright 1.65 image so wdio 10.2 installs ([#1024](https://github.com/tmac1973/haruspex/issues/1024)) ([84a2b83](https://github.com/tmac1973/haruspex/commit/84a2b837e46c235ff4ab65e14652a99aec27de49))
* **glb:** don't report parts passing into each other when they move as one ([#977](https://github.com/tmac1973/haruspex/issues/977)) ([fd7b6d1](https://github.com/tmac1973/haruspex/commit/fd7b6d12598c599a3d4511148569e386690c3587))
* **home:** "Show at most" with a tooltip in the email and news forms ([#971](https://github.com/tmac1973/haruspex/issues/971)) ([e0e6dfd](https://github.com/tmac1973/haruspex/commit/e0e6dfde75df66bfb0bfcff3c6731197b2114cb9))
* **home:** list every card in Add card, greyed with what to set up ([#943](https://github.com/tmac1973/haruspex/issues/943)) ([0f2a7ce](https://github.com/tmac1973/haruspex/commit/0f2a7cec2f617d140baf47aee2f0a3eea6246728))
* **home:** no duplicate inference ids after a reload; cards one height ([#966](https://github.com/tmac1973/haruspex/issues/966)) ([0dd1e12](https://github.com/tmac1973/haruspex/commit/0dd1e12dd456aa93758349566f1f1982adaa40a9))
* **jobs:** break the asset generation import cycle through the job-type barrel ([#965](https://github.com/tmac1973/haruspex/issues/965)) ([353842f](https://github.com/tmac1973/haruspex/commit/353842f7b79ee5c9893111d518416d414a3423bf))
* **jobs:** end a 3D creation or animation turn once its model passes ([#974](https://github.com/tmac1973/haruspex/issues/974)) ([eae3774](https://github.com/tmac1973/haruspex/commit/eae37746c4359e4ed4e34f19985d9033b0e2b5c7))
* **keys:** refuse requests whose stored API key has no value ([#1001](https://github.com/tmac1973/haruspex/issues/1001)) ([b36879c](https://github.com/tmac1973/haruspex/commit/b36879c6daf4ee49b76098aaeedfb9aa69062a8b)), closes [#972](https://github.com/tmac1973/haruspex/issues/972)
* **logs:** a stderr level per sidecar, and a log tab for whisper-video ([#1026](https://github.com/tmac1973/haruspex/issues/1026)) ([8d3c6a9](https://github.com/tmac1973/haruspex/commit/8d3c6a9ab69f7f80c7c4d75f3a8d604f055bd1bf)), closes [#1008](https://github.com/tmac1973/haruspex/issues/1008)
* **logs:** keep memories, replies and search pages out of the logs ([#1014](https://github.com/tmac1973/haruspex/issues/1014)) ([7e514b3](https://github.com/tmac1973/haruspex/commit/7e514b3bfa1763baa9f97b85f9ca128fbb5dd155))
* **mcp:** cap a large tool result where it is made ([#949](https://github.com/tmac1973/haruspex/issues/949)) ([e1521e2](https://github.com/tmac1973/haruspex/commit/e1521e2d60c607f32df264e742ff6799407f5ed4)), closes [#611](https://github.com/tmac1973/haruspex/issues/611)
* **mcp:** keep the update-notified record with the rest of the saved state ([#926](https://github.com/tmac1973/haruspex/issues/926)) ([c39dd71](https://github.com/tmac1973/haruspex/commit/c39dd71e1dac3d7f6e2eb17937dbc83b67e163dc))
* **mcp:** launch a catalog server from what was installed, not the current pin ([#911](https://github.com/tmac1973/haruspex/issues/911)) ([25432b2](https://github.com/tmac1973/haruspex/commit/25432b24d23644309ca1b580a39d1491466770aa))
* **mcp:** redo the old version's setup after an update rolls back ([#930](https://github.com/tmac1973/haruspex/issues/930)) ([dd4ff96](https://github.com/tmac1973/haruspex/commit/dd4ff96a5c29caadff1ec024f6742e8589dafc12))
* **mcp:** wait out a server start already under way instead of starting it again ([#931](https://github.com/tmac1973/haruspex/issues/931)) ([08c5a0f](https://github.com/tmac1973/haruspex/commit/08c5a0fb83c8fcf923b66b8e8d5f8894107501ff))
* **release-test:** follow symlinked sidecars, and fix the skill's packaging notes ([#1030](https://github.com/tmac1973/haruspex/issues/1030)) ([118d122](https://github.com/tmac1973/haruspex/commit/118d12286fd4a8b3390b55ff3ca2b2721e5c8687))
* **secrets:** store-first remote token and a note when the keychain isn't used ([#1016](https://github.com/tmac1973/haruspex/issues/1016)) ([19a5a8d](https://github.com/tmac1973/haruspex/commit/19a5a8d4f32287bc4ab486ef023f8794e8d3bb96))
* **settings:** Subtasks card says sub-agents, not helper agents ([#952](https://github.com/tmac1973/haruspex/issues/952)) ([92e5312](https://github.com/tmac1973/haruspex/commit/92e53127c87443e24bdfa170dc1c0de956e6da6f))
* **specialists:** GLB kind defaults to 48,000 max tokens ([#994](https://github.com/tmac1973/haruspex/issues/994)) ([a030e19](https://github.com/tmac1973/haruspex/commit/a030e19d166a3a39a78dc289119c87460e76a3b1))


### Code Refactoring

* consistent command names, ipc typing, mutex recovery and error contracts ([#1020](https://github.com/tmac1973/haruspex/issues/1020)) ([4d27ef0](https://github.com/tmac1973/haruspex/commit/4d27ef00c89f6a641a1c3b6610a889e9a0a23181))
* dedupe the helpers the 2026-11-06 audit found ([#1019](https://github.com/tmac1973/haruspex/issues/1019)) ([08ef36e](https://github.com/tmac1973/haruspex/commit/08ef36e2e963cf300792423939c4c345e2d31915))
* one naming rule for agent/tools and for .svelte.ts tests ([#1025](https://github.com/tmac1973/haruspex/issues/1025)) ([d22917e](https://github.com/tmac1973/haruspex/commit/d22917ef70e66b0fe9cb27b4d7cbbab44b069d40)), closes [#1010](https://github.com/tmac1973/haruspex/issues/1010)


### Documentation

* **guide:** a 3d-helper page with everything check_3d does and returns ([#976](https://github.com/tmac1973/haruspex/issues/976)) ([2f498fa](https://github.com/tmac1973/haruspex/commit/2f498fa968e8eae64279b3faf514382e22343ff5))
* **guide:** turn Search on with a reranker, not without ([#970](https://github.com/tmac1973/haruspex/issues/970)) ([aeb5383](https://github.com/tmac1973/haruspex/commit/aeb53836e97d9e82aa822fcbb3ab492f53e05a3a))
* **plan:** add the three.js specialist and reference images ([#915](https://github.com/tmac1973/haruspex/issues/915)) ([b42909f](https://github.com/tmac1973/haruspex/commit/b42909feb3c59a92a62507154f2395f6ad58cd2c))
* **plan:** bring the home tab plan up to date with main ([#907](https://github.com/tmac1973/haruspex/issues/907)) ([bea8404](https://github.com/tmac1973/haruspex/commit/bea8404266d2f25006aa2507677ce03fef900e84))
* **plan:** code helpers, model-free tools starting with check_3d ([#942](https://github.com/tmac1973/haruspex/issues/942)) ([1ca92b7](https://github.com/tmac1973/haruspex/commit/1ca92b79392525da5038101135142154eb6863ea))
* **plan:** let a kind turn a specialist's thinking off ([#923](https://github.com/tmac1973/haruspex/issues/923)) ([1e9ddb8](https://github.com/tmac1973/haruspex/commit/1e9ddb8f6c9512c88c9aafe6ae37934aa0435a7e))
* **plan:** mcp catalog server updates ([#909](https://github.com/tmac1973/haruspex/issues/909)) ([e0a7b1e](https://github.com/tmac1973/haruspex/commit/e0a7b1eadda3b0638f6be7ae440193ef0d3e962d))
* **plan:** motion checks for the 3D helper ([#946](https://github.com/tmac1973/haruspex/issues/946)) ([af88871](https://github.com/tmac1973/haruspex/commit/af88871809a7f6abde85062e9b9afdea5edb6336))
* **plan:** plan specialist models, 3D GLB assets first ([#913](https://github.com/tmac1973/haruspex/issues/913)) ([524690a](https://github.com/tmac1973/haruspex/commit/524690a8a1a31f26ca9d4f3bf3b4fa341ba4939d))
* **plan:** search helper live rerun results ([#969](https://github.com/tmac1973/haruspex/issues/969)) ([24735a1](https://github.com/tmac1973/haruspex/commit/24735a13d04daff53188fd44eb6489b43e76fb47))
* **plan:** search helper, ranked code search with an optional reranker ([#951](https://github.com/tmac1973/haruspex/issues/951)) ([#956](https://github.com/tmac1973/haruspex/issues/956)) ([7acfb59](https://github.com/tmac1973/haruspex/commit/7acfb59373e31e6b8be5784d958c55014e998509))
* **readme:** replace the old explainer video with screenshots ([#919](https://github.com/tmac1973/haruspex/issues/919)) ([031a6a5](https://github.com/tmac1973/haruspex/commit/031a6a5beb2da01c7263a50549e73920eed8d85b))
* **readme:** show a system question in the Shell screenshot ([#920](https://github.com/tmac1973/haruspex/issues/920)) ([5cc4284](https://github.com/tmac1973/haruspex/commit/5cc42845d3f139766482d706ec64c39178112401))

## [0.2.15](https://github.com/tmac1973/haruspex/compare/v0.2.14...v0.2.15) (2026-11-02)


### Features

* **chat:** set the folder new chats start in from Settings → Chat ([#822](https://github.com/tmac1973/haruspex/issues/822)) ([a31022d](https://github.com/tmac1973/haruspex/commit/a31022dc3c590e803c2b31e5b947fd77f4c0e84c))
* **image:** keep the image models as a saved list ([#845](https://github.com/tmac1973/haruspex/issues/845)) ([42fd3b5](https://github.com/tmac1973/haruspex/commit/42fd3b5a206e82fa0d7f714980b59c978eb93e6d))
* **image:** let the chat model see and pick the image models ([#849](https://github.com/tmac1973/haruspex/issues/849)) ([78063f8](https://github.com/tmac1973/haruspex/commit/78063f8d0503d9025d3803895215f83160175a58))
* **image:** list several image models in Settings → Image ([#847](https://github.com/tmac1973/haruspex/issues/847)) ([644853c](https://github.com/tmac1973/haruspex/commit/644853c255a27e20303c74c183dfea724c82fecd))
* **image:** route each image call to a saved model that can do it ([#846](https://github.com/tmac1973/haruspex/issues/846)) ([f2ebdbe](https://github.com/tmac1973/haruspex/commit/f2ebdbe0b6b42cb5c6c0f18e33ccb183640f805d))
* **image:** send llama-toolchest edits as jobs where the build takes them ([#830](https://github.com/tmac1973/haruspex/issues/830)) ([af1e249](https://github.com/tmac1973/haruspex/commit/af1e249bf26fdb78fc21d770396e2b2afbda7199))
* **image:** upscale with a llama-toolchest server's upscaler ([#841](https://github.com/tmac1973/haruspex/issues/841)) ([d8530d0](https://github.com/tmac1973/haruspex/commit/d8530d09a473b32b31c693215f8556e248c64d58))
* **jobs:** one editor section open at a time, with required-field markers ([#834](https://github.com/tmac1973/haruspex/issues/834)) ([1d55857](https://github.com/tmac1973/haruspex/commit/1d55857ce3cf6005640358e7e250c854d27a339d))
* **lean:** a lean + files choice that lets chat write text and documents ([#864](https://github.com/tmac1973/haruspex/issues/864)) ([58ecb4f](https://github.com/tmac1973/haruspex/commit/58ecb4f6cf51f7baecd97d77c776134ad73567d2))
* **prompt:** list deferred tool families in the system prompt ([#860](https://github.com/tmac1973/haruspex/issues/860)) ([8b9fd8d](https://github.com/tmac1973/haruspex/commit/8b9fd8dcce4287202d65b2a4e1ae60abd94125fa))
* **settings:** load tool groups when needed, on by default for larger models ([#863](https://github.com/tmac1973/haruspex/issues/863)) ([6cb8670](https://github.com/tmac1973/haruspex/commit/6cb867090213efb68081a3e8bd991f8d75a60bfd))
* **settings:** save generation servers and switch between them in Image, Music and Video ([#837](https://github.com/tmac1973/haruspex/issues/837)) ([feddc6a](https://github.com/tmac1973/haruspex/commit/feddc6a0ed52d6d902ac3016fd5154f1d0dcd70a))
* **slides:** build .pptx decks with PptxGenJS, in landscape or portrait ([#818](https://github.com/tmac1973/haruspex/issues/818)) ([8d35927](https://github.com/tmac1973/haruspex/commit/8d3592732705b9eec2bce2ea6a3055dad47589a3))
* **slides:** native charts and tables ([#820](https://github.com/tmac1973/haruspex/issues/820)) ([fad193e](https://github.com/tmac1973/haruspex/commit/fad193e7388a3b71ca879bbd70ff62b2a790ee35))
* **slides:** show the model its deck, rendered by LibreOffice, so it can fix it ([#821](https://github.com/tmac1973/haruspex/issues/821)) ([55545a0](https://github.com/tmac1973/haruspex/commit/55545a0f4fb6d3f199447c95a55a9d25f18653f3))
* **slides:** themes, seven layouts, speaker notes, and refusing decks that won't fit ([#819](https://github.com/tmac1973/haruspex/issues/819)) ([2154fff](https://github.com/tmac1973/haruspex/commit/2154fff80f4f53c7d736b945ddc18e9154f23d62))
* **tools:** load tool families when the model asks for them ([#857](https://github.com/tmac1973/haruspex/issues/857)) ([7754d42](https://github.com/tmac1973/haruspex/commit/7754d42e7a5080465a64b250a7457e2ae84cde4c))


### Bug Fixes

* **agent:** ask the model to answer steering, and show its answer in chats ([#883](https://github.com/tmac1973/haruspex/issues/883)) ([9e14655](https://github.com/tmac1973/haruspex/commit/9e14655128014513f21871a182313df253296d28))
* **agent:** keep the tools when retrying an empty final answer ([#859](https://github.com/tmac1973/haruspex/issues/859)) ([cf67ce9](https://github.com/tmac1973/haruspex/commit/cf67ce92c0d3d68b62313382d2962124402b13fc))
* **agent:** send a tool's pictures after its result, not on the user's message ([#825](https://github.com/tmac1973/haruspex/issues/825)) ([e603868](https://github.com/tmac1973/haruspex/commit/e603868af2447bd336f8f284a14339d4a75b299a))
* **code:** keep every session tab reachable when many are open ([#872](https://github.com/tmac1973/haruspex/issues/872)) ([7514e90](https://github.com/tmac1973/haruspex/commit/7514e9085c6ea4777df6e5f7049c52a2f7070621))
* **coding:** a repair that changes nothing no longer counts as done ([#890](https://github.com/tmac1973/haruspex/issues/890)) ([4453e37](https://github.com/tmac1973/haruspex/commit/4453e376e13db29267a25a4c9441f9efde77e775))
* **context:** cap a cut message at 16k tokens, with a hint that fits who wrote it ([#858](https://github.com/tmac1973/haruspex/issues/858)) ([6f1e5d1](https://github.com/tmac1973/haruspex/commit/6f1e5d1fc68f41f550637f1280a700b24df6a1a7))
* **context:** never drop the turn's own question when fitting the window ([#866](https://github.com/tmac1973/haruspex/issues/866)) ([80fa3df](https://github.com/tmac1973/haruspex/commit/80fa3df71d0c7b227e66a45222238bf6e9efb44a))
* **drive:** multi-line send, new-session from Settings, and detach's selector ([#856](https://github.com/tmac1973/haruspex/issues/856)) ([ccdd957](https://github.com/tmac1973/haruspex/commit/ccdd957afeb5d439711b77df2d53127a898b6e59))
* **feedback:** keep personal data out of model feedback reports ([#880](https://github.com/tmac1973/haruspex/issues/880)) ([6f7f129](https://github.com/tmac1973/haruspex/commit/6f7f129602b1ed552efe511de89b8c93e8f67052))
* four app items from the 0.2.6 release test ([#855](https://github.com/tmac1973/haruspex/issues/855)) ([ec4a71b](https://github.com/tmac1973/haruspex/commit/ec4a71be9496efed40552103aabe261d3e48fe67))
* **image:** name a missing toolchest model, and probe models a patch adds ([#850](https://github.com/tmac1973/haruspex/issues/850)) ([69dc30a](https://github.com/tmac1973/haruspex/commit/69dc30ad4a4f0f9ee26feb02b4feabdd9b880955))
* **image:** take as many edit pictures as each llama-toolchest model does ([#838](https://github.com/tmac1973/haruspex/issues/838)) ([4bd6027](https://github.com/tmac1973/haruspex/commit/4bd6027afac60db977b36c2da0c2d5ced3f065d5))
* **jobs:** give a job run its own Python sandbox ([#898](https://github.com/tmac1973/haruspex/issues/898)) ([06d9651](https://github.com/tmac1973/haruspex/commit/06d965180b35a8f36f5a38fdab88c68235c507b0))
* **log:** drop html5ever's warnings from the app log ([#836](https://github.com/tmac1973/haruspex/issues/836)) ([7d88cf6](https://github.com/tmac1973/haruspex/commit/7d88cf60b527b9d7b081b970c515e3d8d474c92f))
* **mcp:** GitHub catalog tools match github-mcp-server v1.12.0 ([#844](https://github.com/tmac1973/haruspex/issues/844)) ([893f6a4](https://github.com/tmac1973/haruspex/commit/893f6a4ceeaeb581cf528b924e0ea5152a428fc2))
* **memory:** put recalled memories on the latest user message, not the system prompt ([#852](https://github.com/tmac1973/haruspex/issues/852)) ([7a31d06](https://github.com/tmac1973/haruspex/commit/7a31d069365f9302188aa454c1c1c8fa0e2dd0c9))
* **remote:** answer a refused upload before Windows resets the connection ([#899](https://github.com/tmac1973/haruspex/issues/899)) ([8881a7d](https://github.com/tmac1973/haruspex/commit/8881a7dc4e4b4e473451f3160734572fe51cc086))
* **remote:** debug.tail drops URL queries and inline settings secrets ([#889](https://github.com/tmac1973/haruspex/issues/889)) ([4e2592f](https://github.com/tmac1973/haruspex/commit/4e2592fae4cafed4ac17844fd96f7e5a9150ae27))
* **remote:** keep credentials in URLs and MCP args out of settings.get ([#879](https://github.com/tmac1973/haruspex/issues/879)) ([59edd19](https://github.com/tmac1973/haruspex/commit/59edd19a92b6e7d64a249be42d27a590746d1518))
* **remote:** keep the quote or backtick that closes a URL in debug.tail ([#897](https://github.com/tmac1973/haruspex/issues/897)) ([a1030fb](https://github.com/tmac1973/haruspex/commit/a1030fb65f0d5a751065fca53cdb63a8574ed895))
* **remote:** list the file-exists question as a prompt the API and web page answer ([#871](https://github.com/tmac1973/haruspex/issues/871)) ([328c103](https://github.com/tmac1973/haruspex/commit/328c10331dff712d0a4d9f76a8176e3600f7c32e))
* **shell:** keep every shell tab reachable when many are open ([#873](https://github.com/tmac1973/haruspex/issues/873)) ([f52f08b](https://github.com/tmac1973/haruspex/commit/f52f08b3a58f1cbfbd09ca14ed009aafa9e81405))
* **slides:** a rewrite of a previewed deck keeps its theme and orientation ([#826](https://github.com/tmac1973/haruspex/issues/826)) ([62455d5](https://github.com/tmac1973/haruspex/commit/62455d5267052baa42b59b64ffd35c69e0614717))
* **slides:** an over-full slide's refusal says how many lines fit ([#827](https://github.com/tmac1973/haruspex/issues/827)) ([3fd2130](https://github.com/tmac1973/haruspex/commit/3fd213074c36f89a8b51dac1223740d893964bc3))
* **slides:** bold and pictures written as Markdown, matching column sizes, and axis separators ([#823](https://github.com/tmac1973/haruspex/issues/823)) ([5dda589](https://github.com/tmac1973/haruspex/commit/5dda5897c01d012dd6227e096c17cb6a5b4988bf))
* **slides:** draw a cover's picture, and keep a content slide's subtitle ([#824](https://github.com/tmac1973/haruspex/issues/824)) ([75fdc25](https://github.com/tmac1973/haruspex/commit/75fdc25c8628fc92106f32a4bc09795426178301))
* **slides:** portrait decks read on a phone: larger type, raised lists, stacked columns as one ([#829](https://github.com/tmac1973/haruspex/issues/829)) ([6f37ca0](https://github.com/tmac1973/haruspex/commit/6f37ca05e50871ad6ed8f447d85c0a681fa2d861))
* three app items from the 0.2.15 release test ([#900](https://github.com/tmac1973/haruspex/issues/900)) ([8b2f078](https://github.com/tmac1973/haruspex/commit/8b2f07893fefd507aa23efa4185efd5614ae8ab5))
* **tools:** let a turn revise its own document, and keep a use_tool path beside arguments ([#868](https://github.com/tmac1973/haruspex/issues/868)) ([e3c0cdc](https://github.com/tmac1973/haruspex/commit/e3c0cdcc430556ad4c491e5414a6f6b216653f6a))
* **tools:** let a turn revise its own spreadsheet or deck, as documents can ([#869](https://github.com/tmac1973/haruspex/issues/869)) ([02923ed](https://github.com/tmac1973/haruspex/commit/02923ed48b88a23fdde9014cb2e7554602a81d15))
* **tools:** run a deferred call whose arguments fit, and take hyphenated names ([#865](https://github.com/tmac1973/haruspex/issues/865)) ([025b54e](https://github.com/tmac1973/haruspex/commit/025b54e3b55ef134034b73378b9c886e630636eb))
* **video:** refuse a clip number past the cut instead of hanging video_cut ([#870](https://github.com/tmac1973/haruspex/issues/870)) ([d72e4b0](https://github.com/tmac1973/haruspex/commit/d72e4b0fdc9a62ac653911b5081103c549224824))


### Code Refactoring

* follow the project's conventions where the audit found drift ([#882](https://github.com/tmac1973/haruspex/issues/882)) ([551323c](https://github.com/tmac1973/haruspex/commit/551323c5102b0c2250143fd343232ab0c636eb9e))
* **image:** bind each image backend to an entry instead of the settings ([#843](https://github.com/tmac1973/haruspex/issues/843)) ([4d5eefe](https://github.com/tmac1973/haruspex/commit/4d5eefebe4e576fb66f590cd405f43ebc99b3f9f))
* share the backend call, seed check and small helpers ([#881](https://github.com/tmac1973/haruspex/issues/881)) ([1da811f](https://github.com/tmac1973/haruspex/commit/1da811f103b21c46970ee2440525420a3d9b3bc6))
* **tools:** group the tools into families for deferred loading ([#854](https://github.com/tmac1973/haruspex/issues/854)) ([17a0b94](https://github.com/tmac1973/haruspex/commit/17a0b943b9ab9c88c633db6fab6a501832dee629))


### Documentation

* **plan:** add a GitHub card phase to the home tab plan ([#842](https://github.com/tmac1973/haruspex/issues/842)) ([3205314](https://github.com/tmac1973/haruspex/commit/32053147585f2cdc5e18d490f187f58dc65740c9))
* **plan:** fit the home tab plan to the reworked job editor ([#835](https://github.com/tmac1973/haruspex/issues/835)) ([748da37](https://github.com/tmac1973/haruspex/commit/748da373a49d69ce1e3138ea6cd5e97545361aa9))
* **plan:** home tab of at-a-glance cards ([#832](https://github.com/tmac1973/haruspex/issues/832)) ([b698c15](https://github.com/tmac1973/haruspex/commit/b698c157877d25a90bad359fe23c756dd50cf88f))
* **plan:** plan deferred tool loading ([#851](https://github.com/tmac1973/haruspex/issues/851)) ([1c74a02](https://github.com/tmac1973/haruspex/commit/1c74a02f4eab740680b04b45cf03590540ff6386))
* **plan:** plan image model routing across several backends ([#840](https://github.com/tmac1973/haruspex/issues/840)) ([f877d31](https://github.com/tmac1973/haruspex/commit/f877d312d0ad0f88c13a5270f0e7ffbf71aa4f16))
* **plan:** record the deferred-tools delivery spike ([#853](https://github.com/tmac1973/haruspex/issues/853)) ([702dcf8](https://github.com/tmac1973/haruspex/commit/702dcf866a85184dba5f97ea37d1a3117d846aba))
* **plan:** record the deferred-tools live evaluation ([#861](https://github.com/tmac1973/haruspex/issues/861)) ([7572507](https://github.com/tmac1973/haruspex/commit/757250768eb1f7dedfa7973645461f0702148942))

## [0.2.14](https://github.com/tmac1973/haruspex/compare/v0.2.13...v0.2.14) (2026-10-30)


### Features

* **chat:** add a lean mode tool set and prompt for small models ([#794](https://github.com/tmac1973/haruspex/issues/794)) ([834e258](https://github.com/tmac1973/haruspex/commit/834e25853e974cf37486bd26a8a2df9ddc37aec2))
* **chat:** give each conversation its own working folder ([#778](https://github.com/tmac1973/haruspex/issues/778)) ([c256dae](https://github.com/tmac1973/haruspex/commit/c256dae4508be208a49368fa37a216973e4246a2))
* **jobs:** offer only research jobs in lean mode ([#800](https://github.com/tmac1973/haruspex/issues/800)) ([f9a55d0](https://github.com/tmac1973/haruspex/commit/f9a55d009ae1353106b6adc49a1cf1ad9815ea05))
* **music:** convert dropped WMA, M4A, AAC and Opus files to FLAC with ffmpeg ([#814](https://github.com/tmac1973/haruspex/issues/814)) ([f852b74](https://github.com/tmac1973/haruspex/commit/f852b7425e36e52582517fe7f2b592c51ab21f12))
* **music:** drop an audio file on a composer to use it as a song source ([#790](https://github.com/tmac1973/haruspex/issues/790)) ([7ab2bf8](https://github.com/tmac1973/haruspex/commit/7ab2bf8421f47bee1cecb8ddbb612f30a7b79489))
* **music:** trim a song to a stretch, to use part of it as a reference ([#809](https://github.com/tmac1973/haruspex/issues/809)) ([584474f](https://github.com/tmac1973/haruspex/commit/584474ff67e869efed45f0794f7c0bec2a0b1f56))
* **remote:** apply lean mode to the Remote control client ([#801](https://github.com/tmac1973/haruspex/issues/801)) ([9a5828f](https://github.com/tmac1973/haruspex/commit/9a5828fca22c75b765520c0398ecfe231c315507))
* **settings:** add the lean mode switch and header badge ([#797](https://github.com/tmac1973/haruspex/issues/797)) ([952ab15](https://github.com/tmac1973/haruspex/commit/952ab1504c97df43fd5fd793ad68b21e0975a6d9))
* **settings:** rename settings → agent to chat, move shared defaults to inference ([#773](https://github.com/tmac1973/haruspex/issues/773)) ([f780256](https://github.com/tmac1973/haruspex/commit/f7802566141ca40c9b31873283178c2b1fa4a789))
* **setup:** recommend lean or full mode at the end of the wizard ([#802](https://github.com/tmac1973/haruspex/issues/802)) ([6c90d29](https://github.com/tmac1973/haruspex/commit/6c90d294d84907e1d4bc20f24154ccea4a6c35ac))
* **skills:** let a skill build on another, and let the model set its needs ([#788](https://github.com/tmac1973/haruspex/issues/788)) ([5cee6bf](https://github.com/tmac1973/haruspex/commit/5cee6bfa8573091712e92361fb91976bc2e714cc))
* **skills:** ship a narrate skill for voiceovers and game lines ([#780](https://github.com/tmac1973/haruspex/issues/780)) ([163e613](https://github.com/tmac1973/haruspex/commit/163e613f06410fa7e399ae2a8dce9243f8005da2))
* **speech:** a generate_speech tool that speaks text into a WAV with koko ([#776](https://github.com/tmac1973/haruspex/issues/776)) ([2c8539c](https://github.com/tmac1973/haruspex/commit/2c8539cc98b8c0ef5b1a13a44fe8ec70dc8ce527))
* **tools:** merge the seven office writers into three by content shape ([#805](https://github.com/tmac1973/haruspex/issues/805)) ([202ed05](https://github.com/tmac1973/haruspex/commit/202ed0514d93498c8695b20d5cdf67637f009db2))
* **ui:** hide the Code and Shell tabs in lean mode ([#798](https://github.com/tmac1973/haruspex/issues/798)) ([b3dab4e](https://github.com/tmac1973/haruspex/commit/b3dab4e154d3cc73d5e38837772693e78bc2b050))
* **ui:** offer lean mode to existing users and hint when a model outgrows it ([#804](https://github.com/tmac1973/haruspex/issues/804)) ([b3036cf](https://github.com/tmac1973/haruspex/commit/b3036cf3c7d1600c178f8894f0b9c73f9d1f8a53))


### Bug Fixes

* **build:** build llama-server without OpenSSL, and refuse a build that links it ([#777](https://github.com/tmac1973/haruspex/issues/777)) ([57aead3](https://github.com/tmac1973/haruspex/commit/57aead3f88bdf7697521518219f2578f813fa47f)), closes [#771](https://github.com/tmac1973/haruspex/issues/771)
* **e2e:** drop stream_options when the recorder asks the upstream whole ([#796](https://github.com/tmac1973/haruspex/issues/796)) ([bff3140](https://github.com/tmac1973/haruspex/commit/bff3140816a93dbfdc5de2eb23b0e453f60125a1))
* **music:** say plainly that edit_music can pull out the vocals ([#803](https://github.com/tmac1973/haruspex/issues/803)) ([868b5ff](https://github.com/tmac1973/haruspex/commit/868b5ff7aff850ef2b921e0e4fa5846ab5475ef2))
* **music:** store a long dropped WMA or M4A as MP3 when its FLAC is over the cache limit ([#815](https://github.com/tmac1973/haruspex/issues/815)) ([13e3614](https://github.com/tmac1973/haruspex/commit/13e361458bf263e66d452d6fb024a4733f303e35))
* **sandbox:** give up on a worker that never starts, and spot a missing runtime in a built app ([#783](https://github.com/tmac1973/haruspex/issues/783)) ([9a6e0e2](https://github.com/tmac1973/haruspex/commit/9a6e0e2ca703c894de0d845108bf92cff143e37a))
* **sandbox:** send the workdir sync as binary, so a big folder doesn't freeze the window ([#767](https://github.com/tmac1973/haruspex/issues/767)) ([14f83ee](https://github.com/tmac1973/haruspex/commit/14f83ee87eae08563118e285ae37d460d01f9e5d))
* **sandbox:** show matplotlib figures inline without plt.show() ([#768](https://github.com/tmac1973/haruspex/issues/768)) ([0807ff3](https://github.com/tmac1973/haruspex/commit/0807ff3c764b088be85f00566322a7ee5695eab7))
* **settings:** mark the active model on Windows ([#784](https://github.com/tmac1973/haruspex/issues/784)) ([4ad3080](https://github.com/tmac1973/haruspex/commit/4ad308067b81dfb93a5b8edaa246544d285dff90))
* **setup:** say lean is the recommendation in the mode step's hint ([#813](https://github.com/tmac1973/haruspex/issues/813)) ([4e58f9a](https://github.com/tmac1973/haruspex/commit/4e58f9a7d7d94f82f1f5e323995d87867282ab16))
* **shell:** summarise older turns, retry on vLLM overflow, and read only new terminal output ([#772](https://github.com/tmac1973/haruspex/issues/772)) ([a2b318f](https://github.com/tmac1973/haruspex/commit/a2b318f67133555d37333293e96ca13d6f316c94))
* **skills:** keep stage directions out of a song's lyrics ([#789](https://github.com/tmac1973/haruspex/issues/789)) ([65be00f](https://github.com/tmac1973/haruspex/commit/65be00f8df7c7478bb9a5eecac5935b96d328adc))
* **skills:** keep the research hints out of a skill run ([#770](https://github.com/tmac1973/haruspex/issues/770)) ([3ef3ce8](https://github.com/tmac1973/haruspex/commit/3ef3ce8dfb27f9952f02d5e1988d3c057021c36e))
* **skills:** leave out skills lean mode can't run, and tell the model it is lean ([#810](https://github.com/tmac1973/haruspex/issues/810)) ([9b0ffd2](https://github.com/tmac1973/haruspex/commit/9b0ffd2fc7b99793a5381736e6270df094bc0fb4))
* **skills:** let a skill run decide how much to research, and fold python code ([#769](https://github.com/tmac1973/haruspex/issues/769)) ([a99a3f3](https://github.com/tmac1973/haruspex/commit/a99a3f3168141727b5dcdafa2b8bd7cb829d0dbc))
* **tools:** close three file-writer gaps a 9B hit in the hand test ([#808](https://github.com/tmac1973/haruspex/issues/808)) ([3cdcc56](https://github.com/tmac1973/haruspex/commit/3cdcc5691ea939d7f4342b9a6db6a26e534a00cd)), closes [#807](https://github.com/tmac1973/haruspex/issues/807)
* **tts:** stream read-aloud from koko, so it starts after the first sentence ([#775](https://github.com/tmac1973/haruspex/issues/775)) ([62ba7d6](https://github.com/tmac1973/haruspex/commit/62ba7d6bb7ac0587fc57a0c85874f959c9fc8e4e))


### Performance Improvements

* **server:** keep context checkpoints on Windows ([#786](https://github.com/tmac1973/haruspex/issues/786)) ([7a54bf4](https://github.com/tmac1973/haruspex/commit/7a54bf4c6aa823f090d949a84d13de7e9b6d7407))


### Documentation

* **guide:** trim the media skills page under the size limit ([#795](https://github.com/tmac1973/haruspex/issues/795)) ([0de31bf](https://github.com/tmac1973/haruspex/commit/0de31bfb454b1c0d5c56b1c1c7a36ab5dfba1e18))
* **plan:** plan lean mode for small models ([#793](https://github.com/tmac1973/haruspex/issues/793)) ([f6b6812](https://github.com/tmac1973/haruspex/commit/f6b6812ea37a3626d6af36b41f50e44795d8ef6c))

## [0.2.13](https://github.com/tmac1973/haruspex/compare/v0.2.12...v0.2.13) (2026-10-28)


### Features

* **agent:** give the inference slot back while a long tool runs ([#724](https://github.com/tmac1973/haruspex/issues/724)) ([3313475](https://github.com/tmac1973/haruspex/commit/3313475559ef1d15afbff22545ebe12e3a48d55f))
* **agent:** give the inference slot back while a tool waits on the user ([#729](https://github.com/tmac1973/haruspex/issues/729)) ([d09703c](https://github.com/tmac1973/haruspex/commit/d09703c4545ad978854f4f77b05f63ff1cfcbe20))
* **agent:** let the model report problems with haruspex's tools ([#685](https://github.com/tmac1973/haruspex/issues/685)) ([2bc84f0](https://github.com/tmac1973/haruspex/commit/2bc84f036f13760475ba56bcc806ec55a4a5ff51))
* **capture:** the assistant's screenshots skip the desktop dialog, behind Haruspex's own prompt ([#726](https://github.com/tmac1973/haruspex/issues/726)) ([6eb2a9f](https://github.com/tmac1973/haruspex/commit/6eb2a9f6e195d2b1ad1fdbdde60263c65cefec9e))
* **chat:** run conversations concurrently ([#699](https://github.com/tmac1973/haruspex/issues/699)) ([e745d20](https://github.com/tmac1973/haruspex/commit/e745d20b5c2f2f85e17382c76287bc222a5294d5))
* **chat:** set the chat tab's max steps per turn in Settings → Agent ([#763](https://github.com/tmac1973/haruspex/issues/763)) ([95c3605](https://github.com/tmac1973/haruspex/commit/95c360542eefaa65e856c9cd1e2df74699380714))
* **chat:** steer a running turn and mark busy and unread conversations ([#701](https://github.com/tmac1973/haruspex/issues/701)) ([d88fd2d](https://github.com/tmac1973/haruspex/commit/d88fd2d738c0a70ba3dd5c72c0df54b23b88e18b))
* **feedback:** a Report issue button on failures ([#693](https://github.com/tmac1973/haruspex/issues/693)) ([0d18f11](https://github.com/tmac1973/haruspex/commit/0d18f11d5fc4fd545d1373c537ac63335c0a5b36))
* **feedback:** view and share the model's reports, and save every log in diagnostics ([#691](https://github.com/tmac1973/haruspex/issues/691)) ([167deb2](https://github.com/tmac1973/haruspex/commit/167deb29f2328971a9c6df6094dba22ed91bb470))
* **images:** change only part of a picture with edit_image's area ([#702](https://github.com/tmac1973/haruspex/issues/702)) ([4a71548](https://github.com/tmac1973/haruspex/commit/4a71548182252c63c6453d6985e7020b8850fb67))
* **images:** edit a picture in Chat with edit_image ([#672](https://github.com/tmac1973/haruspex/issues/672)) ([5609d5b](https://github.com/tmac1973/haruspex/commit/5609d5b8f3de8ccb4f92f47d6854c408e6fbdd68))
* **images:** edit and draw with Qwen-Image-Edit-2511 on ComfyUI ([#700](https://github.com/tmac1973/haruspex/issues/700)) ([8cadd93](https://github.com/tmac1973/haruspex/commit/8cadd93573b5d0cef4bd53ef22c75e277114b9a3))
* **images:** edit and upscale on Lemonade ([#682](https://github.com/tmac1973/haruspex/issues/682)) ([14db5bd](https://github.com/tmac1973/haruspex/commit/14db5bd5a325fbe57c68bcce2c918345a8126e43))
* **images:** edit pictures on ComfyUI with Qwen-Image 2.1 ([#678](https://github.com/tmac1973/haruspex/issues/678)) ([485448d](https://github.com/tmac1973/haruspex/commit/485448d3c6c2ae3b85737145ec537d7b3cca2075))
* **images:** edit pictures on the bundled engine with Qwen-Image 2.1 ([#675](https://github.com/tmac1973/haruspex/issues/675)) ([db68fb2](https://github.com/tmac1973/haruspex/commit/db68fb2e399d03d52be2934d5f059553de991f96))
* **images:** extend a picture past its edges on ComfyUI ([#709](https://github.com/tmac1973/haruspex/issues/709)) ([c287e0f](https://github.com/tmac1973/haruspex/commit/c287e0f98f450800539768ad9bfe2b9a9a2f5584))
* **images:** extend a picture past its edges on the bundled engine ([#706](https://github.com/tmac1973/haruspex/issues/706)) ([b75f25b](https://github.com/tmac1973/haruspex/commit/b75f25b49323d8d87ee3d638016f7ab81df85e40))
* **images:** FLUX.2 klein 4B on ComfyUI, for drawing and editing ([#697](https://github.com/tmac1973/haruspex/issues/697)) ([3f97b48](https://github.com/tmac1973/haruspex/commit/3f97b48e3702ef50e001d8b14e1358fefba59d4f))
* **images:** generate, edit and upscale in the background ([#711](https://github.com/tmac1973/haruspex/issues/711)) ([b22cb6c](https://github.com/tmac1973/haruspex/commit/b22cb6c1fb9a3bc2ba0700acaf839e54c876110f))
* **images:** save as on every picture in chat, not only the viewer ([#695](https://github.com/tmac1973/haruspex/issues/695)) ([472b7b9](https://github.com/tmac1973/haruspex/commit/472b7b9fbc879e776e221d8c69fca72ba39ceace))
* **images:** say when Lemonade drops a transparent Ming request's start ([#712](https://github.com/tmac1973/haruspex/issues/712)) ([90a471c](https://github.com/tmac1973/haruspex/commit/90a471cdc8cdfcc2be5139be8433f9dd992c7c62))
* **images:** upscale on ComfyUI with Real-ESRGAN ([#694](https://github.com/tmac1973/haruspex/issues/694)) ([b7307ac](https://github.com/tmac1973/haruspex/commit/b7307aca4354be29680bbb84f222d8404366d5f5))
* **images:** upscale_image, with Real-ESRGAN on the bundled engine ([#679](https://github.com/tmac1973/haruspex/issues/679)) ([25f8a13](https://github.com/tmac1973/haruspex/commit/25f8a1351fb3ae87441875ead50ac356a8da1b17))
* **inference:** admit a returning turn first, and let a turn give its slot back ([#719](https://github.com/tmac1973/haruspex/issues/719)) ([65ed624](https://github.com/tmac1973/haruspex/commit/65ed6244748536239e7e4b0a7a62c55bfcdc16ff))
* **mcp:** edit an existing custom server ([#749](https://github.com/tmac1973/haruspex/issues/749)) ([7d0fb66](https://github.com/tmac1973/haruspex/commit/7d0fb66185499692c5c205ed6f9f8254529ca0b1)), closes [#746](https://github.com/tmac1973/haruspex/issues/746)
* **mcp:** say where MCP secrets live, warn against keys in args and URLs ([#736](https://github.com/tmac1973/haruspex/issues/736)) ([40266ba](https://github.com/tmac1973/haruspex/commit/40266ba5952e0bd42c0b809bee2438c0f6f54300))
* **mcp:** secret environment variables for custom servers ([#739](https://github.com/tmac1973/haruspex/issues/739)) ([d6e8993](https://github.com/tmac1973/haruspex/commit/d6e8993a17e34a66109edd314a658ce5d233797f))
* **music:** generate and edit songs in the background ([#713](https://github.com/tmac1973/haruspex/issues/713)) ([b46323b](https://github.com/tmac1973/haruspex/commit/b46323b8330859b810ceaa184cda870e53dd007d))
* **music:** let the model reuse a song's seed and set its time signature ([#669](https://github.com/tmac1973/haruspex/issues/669)) ([10891ca](https://github.com/tmac1973/haruspex/commit/10891cabdbf7715a5c6a3248b91743cc45da0dc6))
* **music:** restyle, redo, extend and change instruments in a song ([#667](https://github.com/tmac1973/haruspex/issues/667)) ([4761d0a](https://github.com/tmac1973/haruspex/commit/4761d0a4805f46218936d899be032340bd032ad6))
* **remote:** answer the assistant's screenshot prompt from the remote page ([#730](https://github.com/tmac1973/haruspex/issues/730)) ([aa247cd](https://github.com/tmac1973/haruspex/commit/aa247cdef8a818526c76fe16d0d5fbc44e609e4e))
* **remote:** chat, Code session and model controls on the Remote control API ([#756](https://github.com/tmac1973/haruspex/issues/756)) ([f5b8246](https://github.com/tmac1973/haruspex/commit/f5b82467f4454380308c2cec60a673bc0fb2c4ce))
* **remote:** computers let in without a token can't change settings unless allowed ([#757](https://github.com/tmac1973/haruspex/issues/757)) ([9b20b59](https://github.com/tmac1973/haruspex/commit/9b20b5938238359aa4fefef45b0fbb1dd2bd3e0e))
* **remote:** debug log, inference queue and background tasks on the Remote control API ([#753](https://github.com/tmac1973/haruspex/issues/753)) ([44127dd](https://github.com/tmac1973/haruspex/commit/44127ddb1171c78536eaaa035c21b540b87ce0b9))
* **remote:** jobs and settings operations on the Remote control API ([#750](https://github.com/tmac1973/haruspex/issues/750)) ([dd1145c](https://github.com/tmac1973/haruspex/commit/dd1145c2ba9bf59489147fe1ee7623f303539392))
* **remote:** per-chat busy state on the web client ([#704](https://github.com/tmac1973/haruspex/issues/704)) ([d110680](https://github.com/tmac1973/haruspex/commit/d110680acd528dc8a906c4ced445239ed46ef84b))
* **remote:** pictures and /name skills on chat.send and session.send ([#751](https://github.com/tmac1973/haruspex/issues/751)) ([5c87e02](https://github.com/tmac1973/haruspex/commit/5c87e026dcf67bcce44b4ecbc5ed852e3983c816))
* **settings:** say what Haruspex can do with the image model, and name toolchest's instances ([#681](https://github.com/tmac1973/haruspex/issues/681)) ([730a409](https://github.com/tmac1973/haruspex/commit/730a409f1991b7d49044e3fab03bc1e20ae58350))
* **skills:** hide a skill whose backend is off, and tell an image skill what the backend can do ([#723](https://github.com/tmac1973/haruspex/issues/723)) ([ae21b45](https://github.com/tmac1973/haruspex/commit/ae21b4572c3e4366102b94ca19d8a26a870784b4))
* **skills:** ship fix-picture, and a guide page for the media skills ([#725](https://github.com/tmac1973/haruspex/issues/725)) ([8ef8ddb](https://github.com/tmac1973/haruspex/commit/8ef8ddbaabc0f77a40db29f339a5f2e96f1b0cc1))
* **skills:** ship game-assets, and measure make_asset textures against their sprites ([#731](https://github.com/tmac1973/haruspex/issues/731)) ([cdc6c94](https://github.com/tmac1973/haruspex/commit/cdc6c94dbda7bc2d16e0a3bb74885b59f65f6d19))
* **skills:** ship write-song and cut-video ([#732](https://github.com/tmac1973/haruspex/issues/732)) ([21f6951](https://github.com/tmac1973/haruspex/commit/21f6951e08c4aeea10175ab885f808f00ce0a366))
* **tasks:** a background-task registry, with video renders and uploads on it ([#707](https://github.com/tmac1973/haruspex/issues/707)) ([b78fed9](https://github.com/tmac1973/haruspex/commit/b78fed9b371112218755a5c93b09bf712c57ea88))
* **tasks:** task cards and a Tasks chip in the tab bar ([#708](https://github.com/tmac1973/haruspex/issues/708)) ([c0be1ae](https://github.com/tmac1973/haruspex/commit/c0be1aec52faee4391d163bbbe0e00cf1c9e1084))
* **toolchest:** end a lost job at once and delete finished jobs ([#714](https://github.com/tmac1973/haruspex/issues/714)) ([9775bb5](https://github.com/tmac1973/haruspex/commit/9775bb5ca61ab3fd2d9bd1834dedf022e508c48a))
* **video:** a video editing settings section, with a switch for the video tools ([#671](https://github.com/tmac1973/haruspex/issues/671)) ([e6da2ca](https://github.com/tmac1973/haruspex/commit/e6da2cafb11658dcbead28b8f3127c8391a57993))
* **video:** crossfades and loudness normalising in the Kdenlive project ([#668](https://github.com/tmac1973/haruspex/issues/668)) ([8c68e87](https://github.com/tmac1973/haruspex/commit/8c68e879e4e9ac261659d171f26caf6de06615de))
* **video:** find ffmpeg and melt, add Settings → Video and video_probe ([#659](https://github.com/tmac1973/haruspex/issues/659)) ([58d2223](https://github.com/tmac1973/haruspex/commit/58d2223d7f3dd54c97630a098de284f9735494d6))
* **video:** generate videos on llama-toolchest ([#718](https://github.com/tmac1973/haruspex/issues/718)) ([8814f93](https://github.com/tmac1973/haruspex/commit/8814f93624eb07538d5f9acfd0eddf48af3f3354))
* **video:** hide the YouTube upload until Google verifies its scope ([#676](https://github.com/tmac1973/haruspex/issues/676)) ([4d52269](https://github.com/tmac1973/haruspex/commit/4d52269c7ffd2ea86d12e3276542c9363a9974af))
* **video:** make YouTube thumbnails from frames or the image backend ([#665](https://github.com/tmac1973/haruspex/issues/665)) ([11b0bef](https://github.com/tmac1973/haruspex/commit/11b0beffe785ff629ff61ee73a7c58c576d8ae13))
* **video:** read and edit Kdenlive projects, add video_cut and video_edit ([#660](https://github.com/tmac1973/haruspex/issues/660)) ([30d4b76](https://github.com/tmac1973/haruspex/commit/30d4b7681cb59e058593e330fd30fe5aae49fd81))
* **video:** render projects in the background with progress and a follow-up ([#661](https://github.com/tmac1973/haruspex/issues/661)) ([8922bdf](https://github.com/tmac1973/haruspex/commit/8922bdf8531208dacac6db599c0a9fa873e2095d))
* **video:** scene detection and frame contact sheets for vision models ([#664](https://github.com/tmac1973/haruspex/issues/664)) ([a634a9e](https://github.com/tmac1973/haruspex/commit/a634a9ea6ca2294c0d0e482612969c505867738f))
* **video:** transcribe footage, cut silences and write chapters and captions ([#663](https://github.com/tmac1973/haruspex/issues/663)) ([567d271](https://github.com/tmac1973/haruspex/commit/567d27183daa185f1fee3eba452883864ef991f7))
* **video:** upload renders to YouTube after the user confirms ([#666](https://github.com/tmac1973/haruspex/issues/666)) ([9aa49c6](https://github.com/tmac1973/haruspex/commit/9aa49c69bdbb54c8e42e662ab2ae102014fd7013))


### Bug Fixes

* **agent:** ask for the whole answer again after the phantom-image nudge ([#765](https://github.com/tmac1973/haruspex/issues/765)) ([d64c080](https://github.com/tmac1973/haruspex/commit/d64c0803b54d621df424c42b72f296f1f3a9dacf))
* **agent:** tell the model a stopped turn was stopped, so it isn't re-run ([#752](https://github.com/tmac1973/haruspex/issues/752)) ([9dfb48a](https://github.com/tmac1973/haruspex/commit/9dfb48a572c801629d99dfb3207504b1189dffc8)), closes [#594](https://github.com/tmac1973/haruspex/issues/594)
* **appimage:** start the system ffmpeg and melt without the AppImage's libraries ([#674](https://github.com/tmac1973/haruspex/issues/674)) ([67460dd](https://github.com/tmac1973/haruspex/commit/67460dd40cf977163a55098c08703b4b0835fba6))
* **assets:** draw ground that the set's sprites show up on ([#721](https://github.com/tmac1973/haruspex/issues/721)) ([e985dae](https://github.com/tmac1973/haruspex/commit/e985dae1cf0be3ee5441a05f6159c0a1588408e4))
* **deps:** patch zip, rustls, zstd and tokio advisories, and keep queries out of search error logs ([#733](https://github.com/tmac1973/haruspex/issues/733)) ([b88f556](https://github.com/tmac1973/haruspex/commit/b88f556c4150800536461a6091c45dde3be660fd))
* **engine:** don't throw when the switch-on arrives before listen resolves ([#673](https://github.com/tmac1973/haruspex/issues/673)) ([b057930](https://github.com/tmac1973/haruspex/commit/b05793039c8a7a6640935677f6e45cfc504c8a60))
* **images:** stop adding web photos to a picture the model drew ([#683](https://github.com/tmac1973/haruspex/issues/683)) ([e51a66d](https://github.com/tmac1973/haruspex/commit/e51a66da0257a17b7bc38d218250718d4c5830df))
* **lemonade:** run Ming on the discrete GPU, and fit its transparent start ([#716](https://github.com/tmac1973/haruspex/issues/716)) ([80993e1](https://github.com/tmac1973/haruspex/commit/80993e151011abb06b76cf90811621238b911253))
* **logs:** redact the debug log mirror and sidecar argv, and tidy error logging ([#737](https://github.com/tmac1973/haruspex/issues/737)) ([4db64c1](https://github.com/tmac1973/haruspex/commit/4db64c1f329a8c7fe2280dccd55575db57fa9612)), closes [#734](https://github.com/tmac1973/haruspex/issues/734)
* **music:** report a song's measured length, and say when it came out short ([#760](https://github.com/tmac1973/haruspex/issues/760)) ([0745eab](https://github.com/tmac1973/haruspex/commit/0745eabcf95c9830272e9355746d9c178b9ce64c)), closes [#759](https://github.com/tmac1973/haruspex/issues/759)
* **sandbox:** say the Python runtime is missing instead of a bare import failure ([#680](https://github.com/tmac1973/haruspex/issues/680)) ([8508fc0](https://github.com/tmac1973/haruspex/commit/8508fc0707373d64a6d57ec881d8738d5e628f6f))
* **settings:** say a stopped toolchest instance starts on use ([#762](https://github.com/tmac1973/haruspex/issues/762)) ([2f59a44](https://github.com/tmac1973/haruspex/commit/2f59a443c5c08253c4c2a0b67fe9a45799a2892a))
* **settings:** separate the model lists and say what each bundled model can do ([#761](https://github.com/tmac1973/haruspex/issues/761)) ([20146c6](https://github.com/tmac1973/haruspex/commit/20146c6a782202abbd60876e770f5a3d80b56adc))
* **skills:** load a skill on the first call to a tool it covers ([#728](https://github.com/tmac1973/haruspex/issues/728)) ([fb02a9c](https://github.com/tmac1973/haruspex/commit/fb02a9c567e5986de16a9acfe091e8f11ad84723))
* the remote API's "no chat" after a hot reload, and pictures described as asked ([#717](https://github.com/tmac1973/haruspex/issues/717)) ([f6faa11](https://github.com/tmac1973/haruspex/commit/f6faa115098eee9425a2a85ec86ac7cbc731dff5))
* **toolchest:** use a stopped instance and let toolchest start it ([#758](https://github.com/tmac1973/haruspex/issues/758)) ([921028e](https://github.com/tmac1973/haruspex/commit/921028e4e2c25d35f2b59c29055c84da68b16314))
* **tools:** read json and long pages, and say what to do when a tool can't help ([#688](https://github.com/tmac1973/haruspex/issues/688)) ([1ab7051](https://github.com/tmac1973/haruspex/commit/1ab70511611cf764c2f7c26ad1fb581e87937e4b))
* **video:** ask ffmpeg before melt tests a hardware encoder ([#692](https://github.com/tmac1973/haruspex/issues/692)) ([d2af9a5](https://github.com/tmac1973/haruspex/commit/d2af9a5f4057947f28e3f523bc7b212eb154d0dc))
* **video:** find melt under Fedora's mlt-melt and melt-7 names ([#689](https://github.com/tmac1973/haruspex/issues/689)) ([e6ecbd2](https://github.com/tmac1973/haruspex/commit/e6ecbd23e27afa9843e6d7639ecc1c6e104ec1fb))
* **video:** play full screen through a frame, since WebKitGTK shows a fullscreen &lt;video&gt; as black ([#754](https://github.com/tmac1973/haruspex/issues/754)) ([b1c25c1](https://github.com/tmac1973/haruspex/commit/b1c25c160a9eec17ec9e730d97d2a442a6c4dd1a))
* **video:** say when a crossfade or a gain can't be what was asked ([#677](https://github.com/tmac1973/haruspex/issues/677)) ([590eeba](https://github.com/tmac1973/haruspex/commit/590eebab9a4433355b1803d239736dd8607a50f7))


### Code Refactoring

* **image:** share sd-cpp, OpenAI-images and seed helpers across backends ([#740](https://github.com/tmac1973/haruspex/issues/740)) ([d0048ef](https://github.com/tmac1973/haruspex/commit/d0048ef1b088b2676628711f1970b779d9ac6333))
* rename modules to the file-name conventions ([#748](https://github.com/tmac1973/haruspex/issues/748)) ([6c53efb](https://github.com/tmac1973/haruspex/commit/6c53efb1c9d13c95cae526f88f859b13a87c59b1))
* **rust:** share cache file handling and https startup, and drop the raw-token guest cookie ([#735](https://github.com/tmac1973/haruspex/issues/735)) ([677d4e3](https://github.com/tmac1973/haruspex/commit/677d4e315443d122264914939f98742ce6a52266))
* **toolchest:** one module for the image, music and video kinds ([#742](https://github.com/tmac1973/haruspex/issues/742)) ([87ff61d](https://github.com/tmac1973/haruspex/commit/87ff61d09d586d937790da2dc56b24478107f86b))


### Documentation

* **plan:** background tasks and concurrent chat conversations ([#698](https://github.com/tmac1973/haruspex/issues/698)) ([28de7ee](https://github.com/tmac1973/haruspex/commit/28de7ee1d463a44ebc64e5b2f8db5be869abeac6))
* **plan:** video editing with Kdenlive projects, melt renders and YouTube upload ([#658](https://github.com/tmac1973/haruspex/issues/658)) ([b5137b2](https://github.com/tmac1973/haruspex/commit/b5137b2f062f47efaffd0df9bf9eea63818ae8ea))

## [0.2.12](https://github.com/tmac1973/haruspex/compare/v0.2.11...v0.2.12) (2026-10-25)


### Features

* **audio:** save songs from Chat, and a Save as button on the player ([#648](https://github.com/tmac1973/haruspex/issues/648)) ([3f5376d](https://github.com/tmac1973/haruspex/commit/3f5376dfa33d3e06f142b855f50c58b2dc599a2a)), closes [#638](https://github.com/tmac1973/haruspex/issues/638)
* **images:** save generated pictures and songs from Chat, through the overwrite prompt ([#653](https://github.com/tmac1973/haruspex/issues/653)) ([49a1c9a](https://github.com/tmac1973/haruspex/commit/49a1c9aeb569e1746961e228b4c2084b94758e61)), closes [#638](https://github.com/tmac1973/haruspex/issues/638)
* **music:** connect to acestep.cpp's ace-server directly ([#654](https://github.com/tmac1973/haruspex/issues/654)) ([81b4016](https://github.com/tmac1973/haruspex/commit/81b401603606a6655c0935b1e1ff23b1b3b7a296))


### Bug Fixes

* **guest-chat:** accept a link address so a VPN name opens the page ([#655](https://github.com/tmac1973/haruspex/issues/655)) ([3d92788](https://github.com/tmac1973/haruspex/commit/3d92788a35b4118ae14c1749a9ba84609b232077))
* **installer:** don't report a successful uninstall as failed when upgrading on Windows ([#652](https://github.com/tmac1973/haruspex/issues/652)) ([bc108ab](https://github.com/tmac1973/haruspex/commit/bc108aba88a8c49632922d554b4076397a7b1648))
* **installer:** find an install made under the old publisher when upgrading on Windows ([#649](https://github.com/tmac1973/haruspex/issues/649)) ([b393d74](https://github.com/tmac1973/haruspex/commit/b393d74162519bf2efd306509b966a59ebc477db))
* **macos:** reach servers on the local network from the bundled app ([#651](https://github.com/tmac1973/haruspex/issues/651)) ([36b3d37](https://github.com/tmac1973/haruspex/commit/36b3d37cdaf3987d10db823ea1b1962be31ba297))

## [0.2.11](https://github.com/tmac1973/haruspex/compare/v0.2.10...v0.2.11) (2026-10-25)


### Bug Fixes

* **release:** bundle gstreamer plugins into the appimage ([#645](https://github.com/tmac1973/haruspex/issues/645)) ([c46615a](https://github.com/tmac1973/haruspex/commit/c46615a7ef1b3339c03469d01e7bcac8734ac867))

## [0.2.10](https://github.com/tmac1973/haruspex/compare/v0.2.9...v0.2.10) (2026-10-25)


### Features

* **audio:** add a content-addressed audio cache served as haruspex-audio: ([#632](https://github.com/tmac1973/haruspex/issues/632)) ([dd06a54](https://github.com/tmac1973/haruspex/commit/dd06a5472b35d43bd2e5d0a83cfb84a11d29b272)), closes [#630](https://github.com/tmac1973/haruspex/issues/630)
* **audio:** play cached audio inline in answers and tool steps ([#634](https://github.com/tmac1973/haruspex/issues/634)) ([11d12da](https://github.com/tmac1973/haruspex/commit/11d12dafd00bc21a1b45512dad102552f3b9fa5e)), closes [#630](https://github.com/tmac1973/haruspex/issues/630)
* **image:** add lemonade as an image backend ([#627](https://github.com/tmac1973/haruspex/issues/627)) ([a5573fe](https://github.com/tmac1973/haruspex/commit/a5573fec8dedff479c0ba2e364baf798324e4c5d))
* **image:** add llama-toolchest as an image backend ([#633](https://github.com/tmac1973/haruspex/issues/633)) ([5901b69](https://github.com/tmac1973/haruspex/commit/5901b69b74340e3f7255ac3f5118a076be1ae126)), closes [#630](https://github.com/tmac1973/haruspex/issues/630)
* **music:** add a music backend layer and Settings → Music with llama-toolchest ([#635](https://github.com/tmac1973/haruspex/issues/635)) ([44f6b01](https://github.com/tmac1973/haruspex/commit/44f6b014aa72f98773ba5e2b73bd4985b706fd7f)), closes [#630](https://github.com/tmac1973/haruspex/issues/630)
* **music:** add the generate_music tool for chat and code ([#636](https://github.com/tmac1973/haruspex/issues/636)) ([71c5843](https://github.com/tmac1973/haruspex/commit/71c5843799ccb5d5e89173e24f68370f0aa51470)), closes [#630](https://github.com/tmac1973/haruspex/issues/630)


### Bug Fixes

* **audio:** draw the player's own controls, and keep it off closed step cards ([#641](https://github.com/tmac1973/haruspex/issues/641)) ([7412343](https://github.com/tmac1973/haruspex/commit/7412343db4cd4f688a1220205f9ee4c01cbe2931)), closes [#638](https://github.com/tmac1973/haruspex/issues/638)
* **audio:** play songs from a blob, since WebKitGTK can't play the cache's scheme ([#640](https://github.com/tmac1973/haruspex/issues/640)) ([b7662d4](https://github.com/tmac1973/haruspex/commit/b7662d436ca3da6e653141c67dce1d982b400c95)), closes [#638](https://github.com/tmac1973/haruspex/issues/638)
* **audio:** read the song's length from the player, and add volume ([#642](https://github.com/tmac1973/haruspex/issues/642)) ([bc14f9e](https://github.com/tmac1973/haruspex/commit/bc14f9e2f9443f992fa223690a429489367ab7f0)), closes [#638](https://github.com/tmac1973/haruspex/issues/638)
* **chat:** show a vision model the picture generate_image drew ([#629](https://github.com/tmac1973/haruspex/issues/629)) ([e52c1da](https://github.com/tmac1973/haruspex/commit/e52c1da9348fb849f0382cbda0281398d1fec64c))
* **ci:** create the release tag even when release-please fails after creating the release ([#622](https://github.com/tmac1973/haruspex/issues/622)) ([bef3c56](https://github.com/tmac1973/haruspex/commit/bef3c5669adfa6bba247f680759a6a81d5abeb6a))
* **code:** let read-only subtasks run sed -n, cd, loops and quoted pipes ([#625](https://github.com/tmac1973/haruspex/issues/625)) ([2cb2f4a](https://github.com/tmac1973/haruspex/commit/2cb2f4adc909c9b364a62a33ecd0ca8eec7e03a9))
* **image:** give lemonade the same connection section and model dropdown as comfyui ([#628](https://github.com/tmac1973/haruspex/issues/628)) ([1802518](https://github.com/tmac1973/haruspex/commit/1802518cf1cb3127a21deeacce63b89411df1d87))


### Documentation

* **image,music:** record llama-toolchest live results ([#639](https://github.com/tmac1973/haruspex/issues/639)) ([727f44b](https://github.com/tmac1973/haruspex/commit/727f44ba1052d7012eecfc6040320d4a2cd22fcb)), closes [#630](https://github.com/tmac1973/haruspex/issues/630)
* **plan:** llama-toolchest image and music backends ([#631](https://github.com/tmac1973/haruspex/issues/631)) ([6c855be](https://github.com/tmac1973/haruspex/commit/6c855be71e4a949ed0d1343f8851a4ab5d3a88f3))

## [0.2.9](https://github.com/tmac1973/haruspex/compare/v0.2.8...v0.2.9) (2026-10-22)


### Features

* **assets:** draw make_asset textures from a recipe, judge them tiled 3×3 ([#613](https://github.com/tmac1973/haruspex/issues/613)) ([4f9177c](https://github.com/tmac1973/haruspex/commit/4f9177ccede1106cd72b972d9b8c1f0b7a32bcd0))
* **assets:** live check of recipe textures, seamless pictures, two recipe revisions ([#616](https://github.com/tmac1973/haruspex/issues/616)) ([4161ffc](https://github.com/tmac1973/haruspex/commit/4161ffc1cd9e4e117e3fce49179ba921d5c4a96e))
* **assets:** transition sets — 16-tile corner edges, top-down and side-view, in make_asset and the asset job ([#618](https://github.com/tmac1973/haruspex/issues/618)) ([70a64e4](https://github.com/tmac1973/haruspex/commit/70a64e468d000867a8e788054be5a42732f3e9e8))
* **textures:** relief and jitter, and planks, stones, hex, herringbone and tufts layers ([#617](https://github.com/tmac1973/haruspex/issues/617)) ([0715179](https://github.com/tmac1973/haruspex/commit/0715179357b267f1ee987b4613f57fd507aa0d17))


### Bug Fixes

* **agent:** cap run_python output and cut an oversized result before stubbing ([#612](https://github.com/tmac1973/haruspex/issues/612)) ([c5b7d21](https://github.com/tmac1973/haruspex/commit/c5b7d214a382eaad52196c8e05caca703b9ed9a4))
* **agent:** let a capped file request write its file, and say tools are off ([#609](https://github.com/tmac1973/haruspex/issues/609)) ([0637e83](https://github.com/tmac1973/haruspex/commit/0637e83d3addb02d35014b9e4b74bd2a91c8f165))
* **ci:** run e2e-app on ubuntu 24.04, which still ships webkit2gtk-driver ([#621](https://github.com/tmac1973/haruspex/issues/621)) ([c574bef](https://github.com/tmac1973/haruspex/commit/c574befaaf7a3bac9ea9eba241865c47771c9ecc))
* **inference:** size iGPU context to its memory and drop the 8K/16K tiers ([#610](https://github.com/tmac1973/haruspex/issues/610)) ([106c71b](https://github.com/tmac1973/haruspex/commit/106c71b7feda8ebe1d7be0ae163ff3edfa6fae64))


### Documentation

* **plan:** texture follow-ups — new layers, depth, revisions, transition sets ([#614](https://github.com/tmac1973/haruspex/issues/614)) ([#615](https://github.com/tmac1973/haruspex/issues/615)) ([4909bd9](https://github.com/tmac1973/haruspex/commit/4909bd92cfc4e3b7dea306426001b57ac9cfb3bc))

## [0.2.8](https://github.com/tmac1973/haruspex/compare/v0.2.7...v0.2.8) (2026-10-19)


### Bug Fixes

* **agent:** retry an empty answer-only synthesis without tools ([#602](https://github.com/tmac1973/haruspex/issues/602)) ([2dcb992](https://github.com/tmac1973/haruspex/commit/2dcb992fd6fed5272d571c507c665106e046fa9d))
* **bundle:** ship AppStream metainfo so software centres show the author ([#604](https://github.com/tmac1973/haruspex/issues/604)) ([cfee783](https://github.com/tmac1973/haruspex/commit/cfee7834ef0d0d2b0e6a7cd5be42f546b39c3364))
* **shell:** re-wrap the prompt each time so starship users get captures ([#606](https://github.com/tmac1973/haruspex/issues/606)) ([4d6b5c8](https://github.com/tmac1973/haruspex/commit/4d6b5c81fb2978ce4e43430afc6d798d921f21ad))

## [0.2.7](https://github.com/tmac1973/haruspex/compare/v0.2.6...v0.2.7) (2026-10-16)


### Bug Fixes

* **build:** put sd-libs on make app's library path for linuxdeploy ([#597](https://github.com/tmac1973/haruspex/issues/597)) ([0e20082](https://github.com/tmac1973/haruspex/commit/0e20082feb08a306f962211ed04ee1f189216a44))
* **code:** send images attached to a steering message ([#600](https://github.com/tmac1973/haruspex/issues/600)) ([5a9f050](https://github.com/tmac1973/haruspex/commit/5a9f050030fc1e2c6261c2ab2d01fef03b04f958))
* **code:** stop following the transcript when the wheel scrolls up ([#599](https://github.com/tmac1973/haruspex/issues/599)) ([2e66b61](https://github.com/tmac1973/haruspex/commit/2e66b6116f58895d2dd150f3b8614671fad6d450))
* **setup:** fit the wizard to short windows and scroll when it can't ([#598](https://github.com/tmac1973/haruspex/issues/598)) ([fc15488](https://github.com/tmac1973/haruspex/commit/fc15488dac984dffa532fa411c33a74373a9a01c))

## [0.2.6](https://github.com/tmac1973/haruspex/compare/v0.2.5...v0.2.6) (2026-10-16)


### Features

* **code:** background subtasks that report back in a new turn ([#583](https://github.com/tmac1973/haruspex/issues/583)) ([a9b59c5](https://github.com/tmac1973/haruspex/commit/a9b59c5a34683c41c251cffbfb05c756e12a81bf))
* **code:** delegate read-only subtasks to child agents ([#577](https://github.com/tmac1973/haruspex/issues/577)) ([a6d81e2](https://github.com/tmac1973/haruspex/commit/a6d81e2bae53bb0d26e0d275e2f9d94eb67f33b2))
* **code:** show subtasks as cards with live steps and their own stop ([#580](https://github.com/tmac1973/haruspex/issues/580)) ([3acc8a9](https://github.com/tmac1973/haruspex/commit/3acc8a9589cbb71864a57698450ab1bad77db41f))
* **code:** steer the agent to delegate a message's independent asks ([#587](https://github.com/tmac1973/haruspex/issues/587)) ([6ff64ff](https://github.com/tmac1973/haruspex/commit/6ff64ffc882f8f59660a76dade84d03913b6a461))
* **code:** subtasks that write, in their own worktrees ([#582](https://github.com/tmac1973/haruspex/issues/582)) ([dc1e737](https://github.com/tmac1973/haruspex/commit/dc1e7378bc445d99aabee1054bebc05cb69460a7))
* **code:** worktrees, diff and apply for subtasks ([#581](https://github.com/tmac1973/haruspex/issues/581)) ([2de1069](https://github.com/tmac1973/haruspex/commit/2de10690bf591a6e41ed7631831bbe0f86272044))
* **image:** run Qwen-Image 2.1 Turbo on its own schedule in both engines ([#589](https://github.com/tmac1973/haruspex/issues/589)) ([42f9218](https://github.com/tmac1973/haruspex/commit/42f9218c2ac8515330faec0af020d861f6780a1e))
* **jobs:** let autonomous coding hand lookups to read-only subtasks ([#592](https://github.com/tmac1973/haruspex/issues/592)) ([5b4c762](https://github.com/tmac1973/haruspex/commit/5b4c762592175255542b956fc314e7510366eb67))
* **jobs:** nest started jobs under their parent, filter the list, resize it ([#578](https://github.com/tmac1973/haruspex/issues/578)) ([9aa6840](https://github.com/tmac1973/haruspex/commit/9aa684073b77568f79a5123eed845b160adf07ab))


### Bug Fixes

* **code:** apply writing subtasks' changes when node_modules is ignored without a slash ([#584](https://github.com/tmac1973/haruspex/issues/584)) ([2bc7f5a](https://github.com/tmac1973/haruspex/commit/2bc7f5a0c8dd9aef7130d48efdea05a4c08d7a08))
* **code:** nudge a subtask that stops before finishing ([#586](https://github.com/tmac1973/haruspex/issues/586)) ([0edee5e](https://github.com/tmac1973/haruspex/commit/0edee5e08c024d4f6a6066153907670ac6dacd04))
* **image:** run sd-server from a per-user dir, not the shipped sd-libs ([#591](https://github.com/tmac1973/haruspex/issues/591)) ([56aa7b4](https://github.com/tmac1973/haruspex/commit/56aa7b4f1d881371d7c1dc19f574c60e91b7c57a)), closes [#590](https://github.com/tmac1973/haruspex/issues/590)
* **inference:** name a toolchest by the engine it reports ([#588](https://github.com/tmac1973/haruspex/issues/588)) ([2a7b017](https://github.com/tmac1973/haruspex/commit/2a7b017c0a9070c81b33256ff3bb57e27689e0a5))
* **settings:** keep the OpenRouter model catalog out of saved settings ([#576](https://github.com/tmac1973/haruspex/issues/576)) ([2c076ac](https://github.com/tmac1973/haruspex/commit/2c076ac0c9b4f1a86c4f4b1c7d68ca31e9c1dd7c)), closes [#575](https://github.com/tmac1973/haruspex/issues/575)
* **settings:** share saved settings between dev and packaged builds ([#574](https://github.com/tmac1973/haruspex/issues/574)) ([72c87c2](https://github.com/tmac1973/haruspex/commit/72c87c2a9d92074826dffc2865c17273eecd3847))

## [0.2.5](https://github.com/tmac1973/haruspex/compare/v0.2.4...v0.2.5) (2026-10-14)


### Features

* **editor:** highlight code by file type, indent on Tab, list the editor's keys ([#569](https://github.com/tmac1973/haruspex/issues/569)) ([59a1b52](https://github.com/tmac1973/haruspex/commit/59a1b52cbe5e23a10b03e7463e47d175b4c76dc7))
* **jobs:** overview-only toggle for guided planning ([#568](https://github.com/tmac1973/haruspex/issues/568)) ([8591ca1](https://github.com/tmac1973/haruspex/commit/8591ca1cb3f63b75e7e49d3e4eefb9fffd841799))


### Bug Fixes

* **build:** retry Pyodide downloads and never cache a partial wheel ([#571](https://github.com/tmac1973/haruspex/issues/571)) ([fb60b35](https://github.com/tmac1973/haruspex/commit/fb60b3545fa4f67e673c62fc6e35567eb3a60fb1))
* **capture:** pick a window from a scrollable, filterable modal ([#567](https://github.com/tmac1973/haruspex/issues/567)) ([2f1d894](https://github.com/tmac1973/haruspex/commit/2f1d89413590e611c0a0c649fc995cff7a8e18cf))
* **code:** strip the AppImage's PYTHONHOME from Code-mode commands ([#564](https://github.com/tmac1973/haruspex/issues/564)) ([829a0e8](https://github.com/tmac1973/haruspex/commit/829a0e8b15d1e4969ba1073452ffb08d3ffc9e9a))
* **dev:** use npm ci in make dev so it never rewrites package-lock.json ([#570](https://github.com/tmac1973/haruspex/issues/570)) ([4fab7d7](https://github.com/tmac1973/haruspex/commit/4fab7d7c42a2202d5b01e790624cc500ce64c7e9))


### Documentation

* Google verified the OAuth app; restore Sign in with Google in releases ([#572](https://github.com/tmac1973/haruspex/issues/572)) ([4a1fc78](https://github.com/tmac1973/haruspex/commit/4a1fc782ee80d91f4976e92cb8155d18e3b4f033)), closes [#388](https://github.com/tmac1973/haruspex/issues/388)

## [0.2.4](https://github.com/tmac1973/haruspex/compare/v0.2.3...v0.2.4) (2026-10-12)


### Features

* **agent:** run read-only tool calls side by side on parallel servers ([#353](https://github.com/tmac1973/haruspex/issues/353)) ([3d1e3e2](https://github.com/tmac1973/haruspex/commit/3d1e3e2ab9b24aa2a9ad3fdfe1f71e4ef8ec5ee0))
* **agent:** steering hook and code-tab tool profile (code tab phase 3) ([#402](https://github.com/tmac1973/haruspex/issues/402)) ([6fcb6d7](https://github.com/tmac1973/haruspex/commit/6fcb6d751ef9e2542f384d8b31c5fe14f96d89a2))
* **assets:** code-drawn textures with variants in the asset job ([#305](https://github.com/tmac1973/haruspex/issues/305)) ([410ee59](https://github.com/tmac1973/haruspex/commit/410ee590c681f56c5878597e4d6a31130cbe4658))
* **assets:** flag a sheet cut that has a neighbour stuck to it, and ask the judge ([#261](https://github.com/tmac1973/haruspex/issues/261)) ([4eb9e1c](https://github.com/tmac1973/haruspex/commit/4eb9e1cee34ffe0a79c1075244fc53b1bb8ca325))
* **assets:** keep the best rejected attempt, and mark it for review ([#301](https://github.com/tmac1973/haruspex/issues/301)) ([f82cb8e](https://github.com/tmac1973/haruspex/commit/f82cb8ee2eed068a2e52543d7f954b16fae11194))
* **calendar:** add a calendar by its link, read-only ([#346](https://github.com/tmac1973/haruspex/issues/346)) ([f8c3a21](https://github.com/tmac1973/haruspex/commit/f8c3a21f01a68f1bb0d9766e08a95056c8269395))
* **calendar:** read Google contacts with a read-only scope ([#349](https://github.com/tmac1973/haruspex/issues/349)) ([024cc85](https://github.com/tmac1973/haruspex/commit/024cc851e80da0fb279af9da299ba4c05c51d0eb))
* **calendar:** sign in with Google for calendars and contacts ([#347](https://github.com/tmac1973/haruspex/issues/347)) ([c075056](https://github.com/tmac1973/haruspex/commit/c0750565ccd7dc8e68e87e19957ec21b7cf57dae))
* **capture:** no desktop dialog for the Linux camera button; click a window on KDE ([#552](https://github.com/tmac1973/haruspex/issues/552)) ([bc32e85](https://github.com/tmac1973/haruspex/commit/bc32e85f982b232666c461b3567eeccbe815bf42))
* **chat:** capture a window or a dragged-out region, not only the whole screen ([#542](https://github.com/tmac1973/haruspex/issues/542)) ([33e8f31](https://github.com/tmac1973/haruspex/commit/33e8f31fb1e5a65353f0b2bb2e4497942342f26f))
* **chat:** draw images with the configured image backend, inline and kept across reloads ([#262](https://github.com/tmac1973/haruspex/issues/262)) ([11a4ecb](https://github.com/tmac1973/haruspex/commit/11a4ecb6cf91f887f804122212dda59afe14c5fb))
* **chat:** keep the scrollback when a long chat is summarised ([#491](https://github.com/tmac1973/haruspex/issues/491)) ([b1976fb](https://github.com/tmac1973/haruspex/commit/b1976fbf3918b07f839cb68adaa4b0f0fe97ce23))
* **chat:** recall sent messages with up and down in chat and shell ([#381](https://github.com/tmac1973/haruspex/issues/381)) ([a3c289e](https://github.com/tmac1973/haruspex/commit/a3c289e5e6a8c14a8c966f1637283542a2bda685))
* **code:** /compact and the summary in the transcript (code compaction phase 4) ([#473](https://github.com/tmac1973/haruspex/issues/473)) ([e9f56fb](https://github.com/tmac1973/haruspex/commit/e9f56fb528975225eec006b760a5ec5d2730acfa))
* **code:** a Code session in a Windows folder: location and picker (code tab phase 11, milestone 1) ([#457](https://github.com/tmac1973/haruspex/issues/457)) ([99e1e03](https://github.com/tmac1973/haruspex/commit/99e1e03d438fb592d590b139cf07efb8965406d5))
* **code:** a WSL session's files, search and editor windows in its distro (code tab phase 10, milestone 3) ([#433](https://github.com/tmac1973/haruspex/issues/433)) ([fddfb02](https://github.com/tmac1973/haruspex/commit/fddfb02c9a1c2dc1a96b397f2244c810de98897f))
* **code:** background processes for the headless runner (code tab phase 2) ([#401](https://github.com/tmac1973/haruspex/issues/401)) ([df955e7](https://github.com/tmac1973/haruspex/commit/df955e776a9122bb49e60afa8e246169eebefcde))
* **code:** camera button to attach a window screenshot to the next message ([#521](https://github.com/tmac1973/haruspex/issues/521)) ([b743ad6](https://github.com/tmac1973/haruspex/commit/b743ad6aced4a8cd4099d6c7cbcd81ab64fd0bc6))
* **code:** cap the memory of the agent's commands ([#358](https://github.com/tmac1973/haruspex/issues/358)) ([3c9aee1](https://github.com/tmac1973/haruspex/commit/3c9aee1173d090e87b4b79a734fe47f40cfcb7af))
* **code:** code session store and turn runner (code tab phase 4) ([#405](https://github.com/tmac1973/haruspex/issues/405)) ([b9c93cb](https://github.com/tmac1973/haruspex/commit/b9c93cbe72576c048821a8c0e264c6eec49d5a52))
* **code:** code_sessions storage and commands ([#406](https://github.com/tmac1973/haruspex/issues/406)) ([d1bcde8](https://github.com/tmac1973/haruspex/commit/d1bcde89a1e94b5bc874c775681247ac2f2890e1))
* **code:** compaction core for Code sessions (code compaction phase 2) ([#471](https://github.com/tmac1973/haruspex/issues/471)) ([4ea9cc4](https://github.com/tmac1973/haruspex/commit/4ea9cc45c50a86d391aac3a68b3ca3fed2c305f3))
* **code:** editor windows with live reload (code tab phase 6b) ([#415](https://github.com/tmac1973/haruspex/issues/415)) ([d3405b8](https://github.com/tmac1973/haruspex/commit/d3405b86c0318a4f3c5ed527924a5b7545f59f3e))
* **code:** folder-not-found, notices across restarts and session handoff fixes (code tab phase 9a) ([#421](https://github.com/tmac1973/haruspex/issues/421)) ([f7cf5bd](https://github.com/tmac1973/haruspex/commit/f7cf5bdd60399a5c8667c0de8566798b109be9b7))
* **code:** fork from a message and detach sessions (code tab phase 7) ([#416](https://github.com/tmac1973/haruspex/issues/416)) ([fc943f0](https://github.com/tmac1973/haruspex/commit/fc943f03bf89a50384a749e47a26b3127b974503))
* **code:** git and repo trust inside a WSL session's distro (code tab phase 10, milestone 4) ([#435](https://github.com/tmac1973/haruspex/issues/435)) ([5f76db4](https://github.com/tmac1973/haruspex/commit/5f76db44df4fffbaca29868a93b92ca1be40f8dd))
* **code:** git branch control, worktree forks and one writer per folder (code tab phase 7b) ([#417](https://github.com/tmac1973/haruspex/issues/417)) ([2064f17](https://github.com/tmac1973/haruspex/commit/2064f1722a35a854a848ae8894a5f2687e2a1c3d))
* **code:** no open_in_shell in a turn started from another computer ([#470](https://github.com/tmac1973/haruspex/issues/470)) ([ba91613](https://github.com/tmac1973/haruspex/commit/ba9161393bd2c58bc0f21604a5b97a7935fb701a))
* **code:** open the Code tab to Windows folders for everyone (phase 11, M4) ([#465](https://github.com/tmac1973/haruspex/issues/465)) ([6d6b758](https://github.com/tmac1973/haruspex/commit/6d6b7580fe65763d20bd1623b80854d034bc7422))
* **code:** open_in_shell, open_in_editor and file links (code tab phase 6) ([#414](https://github.com/tmac1973/haruspex/issues/414)) ([741825b](https://github.com/tmac1973/haruspex/commit/741825b6b939d79c17f7a45f3ac7fe18f04000a4))
* **code:** PowerShell commands in a Job object for a Windows folder (code tab phase 11, milestone 2) ([#459](https://github.com/tmac1973/haruspex/issues/459)) ([20ea529](https://github.com/tmac1973/haruspex/commit/20ea529194024bf10a1a960b3b046296e0a8d617))
* **code:** queued approval prompts, rewrite-after-command and a split agent loop (code tab phase 9b) ([#422](https://github.com/tmac1973/haruspex/issues/422)) ([3afc2ca](https://github.com/tmac1973/haruspex/commit/3afc2ca0ec903236bf9de08522583edaac2274fc))
* **code:** run a WSL session's commands inside its distro (code tab phase 10, milestone 2) ([#430](https://github.com/tmac1973/haruspex/issues/430)) ([4a49044](https://github.com/tmac1973/haruspex/commit/4a49044b742bee240de651ec21d9e20bbff34d1f))
* **code:** start a new session in its own worktree ([#514](https://github.com/tmac1973/haruspex/issues/514)) ([8edae33](https://github.com/tmac1973/haruspex/commit/8edae33a69854d10f45ddd0cce649d73b2180784))
* **code:** store a WSL session's distro and Linux root (code tab phase 10, milestone 1) ([#427](https://github.com/tmac1973/haruspex/issues/427)) ([2ed7662](https://github.com/tmac1973/haruspex/commit/2ed7662064e387d81e922db4195ca749bc9f41f3))
* **code:** summarise a long session's older turns (code compaction phase 3) ([#472](https://github.com/tmac1973/haruspex/issues/472)) ([448ce29](https://github.com/tmac1973/haruspex/commit/448ce298dfdf42856947de391b5706c6f7d686ae))
* **code:** the Code tab (code tab phase 5) ([#412](https://github.com/tmac1973/haruspex/issues/412)) ([190fa8a](https://github.com/tmac1973/haruspex/commit/190fa8a4ede3ea86d12558dd89a0d40cf2d509e2))
* **code:** the Code tab on Windows, through WSL (code tab phase 10, milestone 5) ([#438](https://github.com/tmac1973/haruspex/issues/438)) ([02ae309](https://github.com/tmac1973/haruspex/commit/02ae309cb591ee2e3aac5e0e6d61eee54eab809c))
* **code:** the memory limit inside WSL, when the Linux user lingers ([#453](https://github.com/tmac1973/haruspex/issues/453)) ([675872d](https://github.com/tmac1973/haruspex/commit/675872d80fb0198d48d0d091fa4b2c1f57b061c9))
* **coding:** an unattended run is refused when its shell reaches Haruspex's own data or services ([#259](https://github.com/tmac1973/haruspex/issues/259)) ([352fffe](https://github.com/tmac1973/haruspex/commit/352fffe0bbf41376b2d252836f2b096ec8639314))
* **email:** draft replies and new mail for the user to review and send ([#266](https://github.com/tmac1973/haruspex/issues/266)) ([8adc022](https://github.com/tmac1973/haruspex/commit/8adc0228854add71d8c7b44ce201e500501f96af))
* **email:** keep account passwords in the system keychain ([#265](https://github.com/tmac1973/haruspex/issues/265)) ([49b7b27](https://github.com/tmac1973/haruspex/commit/49b7b27e01cc05d016c4cf8708ecc7179228a831))
* **engine:** one surface for Code sessions across windows (remote API phase 2) ([#431](https://github.com/tmac1973/haruspex/issues/431)) ([fba279c](https://github.com/tmac1973/haruspex/commit/fba279c121b11e94d85ea7e6e2456e47ac1368b4))
* **guide:** let the model read the user guide with haruspex_docs ([#378](https://github.com/tmac1973/haruspex/issues/378)) ([c977f44](https://github.com/tmac1973/haruspex/commit/c977f4482215041b30e74e7d5e5ebdda7689a866))
* **help:** link the online user guide from the F1 window ([#384](https://github.com/tmac1973/haruspex/issues/384)) ([f10064f](https://github.com/tmac1973/haruspex/commit/f10064fb5c51e60f6781db18158c0e7bce7237c5))
* **image:** draw tileable textures from a recipe ([#304](https://github.com/tmac1973/haruspex/issues/304)) ([15f2f3e](https://github.com/tmac1973/haruspex/commit/15f2f3e326bc4d2f1a8377226b18150f5c6c1ded))
* **image:** generate a game's art: sprites, sheets and tiling textures, on ComfyUI or a bundled engine ([#252](https://github.com/tmac1973/haruspex/issues/252)) ([6f43106](https://github.com/tmac1973/haruspex/commit/6f43106ca4b625a72eb402eab18edf556e6f64a2))
* images, the Python sandbox and memory on by default for new installs ([#344](https://github.com/tmac1973/haruspex/issues/344)) ([4e4b256](https://github.com/tmac1973/haruspex/commit/4e4b2561cc7fddd86f633696adcc763844e4efb3))
* **inference:** let local models use system RAM ([#407](https://github.com/tmac1973/haruspex/issues/407)) ([88b8d06](https://github.com/tmac1973/haruspex/commit/88b8d0637f3759a8752d3b0196a26329da179031))
* **inference:** parallel streams and extra llama-server arguments ([#411](https://github.com/tmac1973/haruspex/issues/411)) ([f264ac3](https://github.com/tmac1973/haruspex/commit/f264ac30caef73f4970754a7bdfaa33ccc4253fa))
* **jobs:** browse and edit jobs while a run is live; chained stages go first in the queue ([#258](https://github.com/tmac1973/haruspex/issues/258)) ([3cdb3fe](https://github.com/tmac1973/haruspex/commit/3cdb3fea6497f6c10dd3db252b8ed210c627ce19))
* **jobs:** duplicate a job from its editor ([#281](https://github.com/tmac1973/haruspex/issues/281)) ([5f65da4](https://github.com/tmac1973/haruspex/commit/5f65da434f84dc1ae9e63fba103fbd712f6cb110))
* **jobs:** edit plans in an in-app editor at review checkpoints ([#350](https://github.com/tmac1973/haruspex/issues/350)) ([cffc53c](https://github.com/tmac1973/haruspex/commit/cffc53c31de543e30c110a29433103d5f67d0310))
* **jobs:** name chained coding jobs after the plan, and let each chained stage pick its model ([#256](https://github.com/tmac1973/haruspex/issues/256)) ([fbfaf07](https://github.com/tmac1973/haruspex/commit/fbfaf07568acbbff02ff0814bb615d3e62a53153))
* **jobs:** record context pressure per step, and a lite verification mode for planning ([#267](https://github.com/tmac1973/haruspex/issues/267)) ([298ee38](https://github.com/tmac1973/haruspex/commit/298ee38c441ee6b1050ad0cd0184b4fea34dcc9c))
* **jobs:** remove max attempts per step from autonomous coding ([#395](https://github.com/tmac1973/haruspex/issues/395)) ([1938549](https://github.com/tmac1973/haruspex/commit/1938549c0fb918283e84d4b112a530431dd6f67f))
* **jobs:** remove the per-step context mode ([#394](https://github.com/tmac1973/haruspex/issues/394)) ([0a5bd7f](https://github.com/tmac1973/haruspex/commit/0a5bd7fbdc157037147845d4ba79c197aaf65a1a)), closes [#393](https://github.com/tmac1973/haruspex/issues/393)
* **jobs:** resume a chain from the run that stopped it ([#297](https://github.com/tmac1973/haruspex/issues/297)) ([db124d5](https://github.com/tmac1973/haruspex/commit/db124d57d7226901776247e15050c2a9f9e2691e))
* **logs:** mirror the agent debug log to a file in dev builds ([#410](https://github.com/tmac1973/haruspex/issues/410)) ([9f5e4ef](https://github.com/tmac1973/haruspex/commit/9f5e4ef6c93f3ad5ba4f087cb4eefb7879b8c4db))
* **logs:** move the log viewer's tabs into a sidebar ([#386](https://github.com/tmac1973/haruspex/issues/386)) ([b6c5c27](https://github.com/tmac1973/haruspex/commit/b6c5c279a1cd4e1b660fc2cc5eef25c0b3f40e77))
* **logs:** search stats by day, and an image tab in the log viewer ([#385](https://github.com/tmac1973/haruspex/issues/385)) ([574ea9e](https://github.com/tmac1973/haruspex/commit/574ea9e85f7c4966bb6c2c0c38254230f5d448ae))
* **mcp:** add a headless browser (Playwright) to the catalog ([#524](https://github.com/tmac1973/haruspex/issues/524)) ([ead9192](https://github.com/tmac1973/haruspex/commit/ead91929898e6027f251affa5487f304c494d453))
* **mcp:** pass a tool's images to the model, and turn on Playwright's screenshot, resize and evaluate ([#530](https://github.com/tmac1973/haruspex/issues/530)) ([e12e69f](https://github.com/tmac1973/haruspex/commit/e12e69fc9970952cf875f6e5fbdec36a88181c5c))
* **memory:** catch duplicates the similarity check misses ([#382](https://github.com/tmac1973/haruspex/issues/382)) ([89d0222](https://github.com/tmac1973/haruspex/commit/89d022280edec84799c259760555197fadd77b85))
* **owner:** let trusted computers in without a token, and a clearer Remote control panel ([#448](https://github.com/tmac1973/haruspex/issues/448)) ([4d3cae5](https://github.com/tmac1973/haruspex/commit/4d3cae53bac52d17ff9ebc24102dd3a606d2f5c4))
* **owner:** remote control over HTTP, the owner API (remote API phase 3) ([#432](https://github.com/tmac1973/haruspex/issues/432)) ([1b6c880](https://github.com/tmac1973/haruspex/commit/1b6c8806f92bbb85a62103a2e76221d8e6af6dae))
* **owner:** serve Settings → Remote control over HTTPS only ([#475](https://github.com/tmac1973/haruspex/issues/475)) ([09faded](https://github.com/tmac1973/haruspex/commit/09faded5794f14e379f6bcaecaae3d049a85aad8))
* **planning:** run guided planning with a planning skill ([#368](https://github.com/tmac1973/haruspex/issues/368)) ([9df1ba4](https://github.com/tmac1973/haruspex/commit/9df1ba40d267c330f9e2d607eef6ebb3b1514479))
* **planning:** show the outline as a readable list under a short question ([#257](https://github.com/tmac1973/haruspex/issues/257)) ([25a4f81](https://github.com/tmac1973/haruspex/commit/25a4f8185c31319854a258ca6af2407a19de7663))
* **questions:** make multi-select questions something models actually ask ([#351](https://github.com/tmac1973/haruspex/issues/351)) ([8f3e041](https://github.com/tmac1973/haruspex/commit/8f3e04161a17cd983f45ddfef3f2f007e1bc33c1))
* **remote:** let guest chat trust listed computers or the whole network ([#522](https://github.com/tmac1973/haruspex/issues/522)) ([038b45c](https://github.com/tmac1973/haruspex/commit/038b45ca04f45aa19199f5552b69c7e387b607f6))
* **remote:** name a WSL distro when a remote client makes a session ([#445](https://github.com/tmac1973/haruspex/issues/445)) ([288e3c7](https://github.com/tmac1973/haruspex/commit/288e3c74abfa00f11d5fcf637175811c5b6de4f7))
* **remote:** serve guest chat over https ([#518](https://github.com/tmac1973/haruspex/issues/518)) ([2be436c](https://github.com/tmac1973/haruspex/commit/2be436c5d9c49ccf8809d447e2482b54c121589b))
* **remote:** show Code compaction in the API and web client ([#488](https://github.com/tmac1973/haruspex/issues/488)) ([2e65d61](https://github.com/tmac1973/haruspex/commit/2e65d611aad6748f2d1647ffe31f75283e81df7f)), closes [#486](https://github.com/tmac1973/haruspex/issues/486)
* **remote:** trade the guest link token for a derived, renewing cookie ([#519](https://github.com/tmac1973/haruspex/issues/519)) ([99a63e9](https://github.com/tmac1973/haruspex/commit/99a63e9f49a68fa03d64c2256811d9aed4b1eaa8))
* right-click the working folder to open it in the file manager ([#343](https://github.com/tmac1973/haruspex/issues/343)) ([6cc6786](https://github.com/tmac1973/haruspex/commit/6cc6786910fd5c31995c0fa75c2f90555959faf4))
* **secrets:** encrypted-file fallback and namespaces for every credential ([#326](https://github.com/tmac1973/haruspex/issues/326)) ([9f63555](https://github.com/tmac1973/haruspex/commit/9f635557d1633fcbafdb745bdd4a6e1767abb91b))
* **secrets:** MCP setup secrets in the secret store; no secrets over IPC ([#328](https://github.com/tmac1973/haruspex/issues/328)) ([cb33d6b](https://github.com/tmac1973/haruspex/commit/cb33d6b01270d03e30c191c28c95f4cf2203b2ed))
* **secrets:** move CalDAV, Brave, ComfyUI and proxy credentials to the secret store ([#327](https://github.com/tmac1973/haruspex/issues/327)) ([841999d](https://github.com/tmac1973/haruspex/commit/841999d48f707c5ab500086fbfd66fbd80fb37f0))
* **secrets:** move inference API keys and the remote token to the secret store ([#329](https://github.com/tmac1973/haruspex/issues/329)) ([0d91888](https://github.com/tmac1973/haruspex/commit/0d918880e7aa1f8621a5e41d6fe7c94b9c28bb09))
* separate web search and network proxies; sandbox network access ([#325](https://github.com/tmac1973/haruspex/issues/325)) ([45903c8](https://github.com/tmac1973/haruspex/commit/45903c8e91e1bfdcf1d5507247a7dfa1965353e4))
* **settings:** move pictures in answers from General to Agent ([#383](https://github.com/tmac1973/haruspex/issues/383)) ([274dd09](https://github.com/tmac1973/haruspex/commit/274dd090ed0f4b0118ba89b8d387dae48cac4c1d))
* **setup:** offer a larger model using system RAM ([#408](https://github.com/tmac1973/haruspex/issues/408)) ([ac412c3](https://github.com/tmac1973/haruspex/commit/ac412c37733fc432c0bdf5f84b8ceee2888090cb))
* **shell,code:** screen, window and region capture from the Shell and Code camera buttons ([#547](https://github.com/tmac1973/haruspex/issues/547)) ([4ce38d2](https://github.com/tmac1973/haruspex/commit/4ce38d25560a5decd83d97733404757bf7c6c45b))
* **shell:** a Read-only / Full access toggle and Open in Code (code tab phase 8) ([#420](https://github.com/tmac1973/haruspex/issues/420)) ([140487b](https://github.com/tmac1973/haruspex/commit/140487b0d5d6e437400f578ce10a9a7ea55a2ab4))
* **shell:** cap the memory of each Shell tab's terminal ([#369](https://github.com/tmac1973/haruspex/issues/369)) ([e376297](https://github.com/tmac1973/haruspex/commit/e3762972ea54b50fc0f711dd1c70edfce1a1b2c9))
* **shell:** capture a window and send it to the assistant ([#309](https://github.com/tmac1973/haruspex/issues/309)) ([6497d54](https://github.com/tmac1973/haruspex/commit/6497d5482471ee32dd767976df5563516b668708))
* **shell:** the code-mode assistant can make sprites, icons and textures into the project ([#263](https://github.com/tmac1973/haruspex/issues/263)) ([60ee040](https://github.com/tmac1973/haruspex/commit/60ee0400dbe87ea1539d1fbb3ace532483147fc1))
* show the full chat name in a sidebar tooltip ([#513](https://github.com/tmac1973/haruspex/issues/513)) ([6f62359](https://github.com/tmac1973/haruspex/commit/6f6235903a59a1f33e5f1d299d72157829a6e7e4))
* **site:** publish the user guide on the website ([#380](https://github.com/tmac1973/haruspex/issues/380)) ([cab26b5](https://github.com/tmac1973/haruspex/commit/cab26b5791f132850b8f472904042db5009776c3))
* **skills:** /init drafts the repo's AGENTS.md for review ([#364](https://github.com/tmac1973/haruspex/issues/364)) ([f37ee77](https://github.com/tmac1973/haruspex/commit/f37ee77ebed2bd9d932ec5bb790b9579b8a5f9b5))
* **skills:** draft the first planning skills ([#366](https://github.com/tmac1973/haruspex/issues/366)) ([1ffcd7c](https://github.com/tmac1973/haruspex/commit/1ffcd7c31a86a1d17895bee4f9c6dd78449c8ea2))
* **skills:** find and parse Agent Skills on disk ([#355](https://github.com/tmac1973/haruspex/issues/355)) ([d42bbe2](https://github.com/tmac1973/haruspex/commit/d42bbe2767a50ef2bb75f0e4f3291fd9e960494d))
* **skills:** let the model save and change skills, with approval ([#363](https://github.com/tmac1973/haruspex/issues/363)) ([a74dde5](https://github.com/tmac1973/haruspex/commit/a74dde5b507ededfeada15d39d0bddf4c5930ef2))
* **skills:** load skills in Chat and Shell turns; Settings → Skills ([#356](https://github.com/tmac1973/haruspex/issues/356)) ([bd7cdab](https://github.com/tmac1973/haruspex/commit/bd7cdab74931a6030a1ce74c7716ff73c625690c))
* **skills:** read AGENTS.md in both Shell modes ([#359](https://github.com/tmac1973/haruspex/issues/359)) ([d16b213](https://github.com/tmac1973/haruspex/commit/d16b2133013874a5aa8da89acd8121c0e70dd4e0))
* **skills:** read the repo's AGENTS.md into Code mode turns ([#357](https://github.com/tmac1973/haruspex/issues/357)) ([708b438](https://github.com/tmac1973/haruspex/commit/708b438ecc33d3ee084a053ea3bb5f84f612001b))
* **skills:** run skills with /name in Chat and Shell ([#361](https://github.com/tmac1973/haruspex/issues/361)) ([96f5cd1](https://github.com/tmac1973/haruspex/commit/96f5cd188645bff1a01b6f75717719b0e2a0b637))
* **skills:** ship guided-planning and code-audit skills ([#529](https://github.com/tmac1973/haruspex/issues/529)) ([b8ac239](https://github.com/tmac1973/haruspex/commit/b8ac2395dde27f71ea3017e36cd68d034552410a))
* **skills:** ship skills as ordinary files in the user's skills folder ([#367](https://github.com/tmac1973/haruspex/issues/367)) ([f7b2b4e](https://github.com/tmac1973/haruspex/commit/f7b2b4ee7dddb795ca36bcc4842588c39662a8b4))
* **skills:** tie repo trust to the repo, and revoke it from the badge ([#360](https://github.com/tmac1973/haruspex/issues/360)) ([4e9d9d7](https://github.com/tmac1973/haruspex/commit/4e9d9d7a8c0bd794fcc56238d66207d8b2d92f58))
* **web:** a file viewer, images, code highlighting and a lighter bundle for the web client ([#455](https://github.com/tmac1973/haruspex/issues/455)) ([e5e20a4](https://github.com/tmac1973/haruspex/commit/e5e20a422a4b8da8d10e5de47e98fcd1c0ba3e0c))
* **web:** answer images and every prompt on the web page ([#467](https://github.com/tmac1973/haruspex/issues/467)) ([d54ed41](https://github.com/tmac1973/haruspex/commit/d54ed41e00d76abc77136f7e2aa95bab63de3959))
* **web:** chat in the web client (remote API phase 5) ([#463](https://github.com/tmac1973/haruspex/issues/463)) ([93efd78](https://github.com/tmac1973/haruspex/commit/93efd786915ed91eab2c29b867ff18bbdb4cb976))
* **web:** the web client, Code sessions in a browser (remote API phase 4) ([#434](https://github.com/tmac1973/haruspex/issues/434)) ([e3dd3af](https://github.com/tmac1973/haruspex/commit/e3dd3afefebc49d2c89c94e41d2c2d73b3a22cbe))


### Bug Fixes

* **agent:** drop turns with headroom and a fixed note (code compaction phase 1) ([#469](https://github.com/tmac1973/haruspex/issues/469)) ([be71c88](https://github.com/tmac1973/haruspex/commit/be71c8884c80ce5ac2a47a364d95ff9e6ea9baac))
* **agent:** keep the tools on the final answer call, so the prompt stays cached ([#485](https://github.com/tmac1973/haruspex/issues/485)) ([5553328](https://github.com/tmac1973/haruspex/commit/55533288bdfe10bfa1ae6ce415bdd003362cbfd6))
* **agent:** learn the token estimate correction per backend ([#489](https://github.com/tmac1973/haruspex/issues/489)) ([a70a629](https://github.com/tmac1973/haruspex/commit/a70a629b1534072fcea1ffdf2e782567493784f8))
* **agent:** record a turn's messages as the loop adds them ([#468](https://github.com/tmac1973/haruspex/issues/468)) ([17ceccf](https://github.com/tmac1973/haruspex/commit/17ceccffbe589c88356bb5a0f5ed0cc91bc81dca))
* **agent:** refuse malformed sheet, slide and web tool input instead of writing it ([#497](https://github.com/tmac1973/haruspex/issues/497)) ([7983749](https://github.com/tmac1973/haruspex/commit/7983749ec2addaf305f605a5aa776f05d0c7aa89))
* **agent:** tell the model a nudge is an automatic check, not the user ([#333](https://github.com/tmac1973/haruspex/issues/333)) ([c495ea8](https://github.com/tmac1973/haruspex/commit/c495ea809d770c296b4585946e5f03a4b87d86d4))
* **assets:** a chain's asset job hands off to coding when re-run by hand ([#296](https://github.com/tmac1973/haruspex/issues/296)) ([636c244](https://github.com/tmac1973/haruspex/commit/636c244a40885dde162ea34487195a1252c6bcc9))
* **assets:** judge a code-drawn texture against what its recipe draws ([#308](https://github.com/tmac1973/haruspex/issues/308)) ([e7c75f5](https://github.com/tmac1973/haruspex/commit/e7c75f50a1a21809b37d7da67b78970e06806bf3))
* **build:** build sidecars on macOS and fetch node/uv in make dev ([#440](https://github.com/tmac1973/haruspex/issues/440)) ([315ac4d](https://github.com/tmac1973/haruspex/commit/315ac4d8c11eb36e4408428269a62df03e3c2fb0))
* **chat:** fence the transcript when summarising, and compact on the server's real count ([#537](https://github.com/tmac1973/haruspex/issues/537)) ([790ac42](https://github.com/tmac1973/haruspex/commit/790ac42361b925dbd016e71ff9e527ac59374cd4)), closes [#536](https://github.com/tmac1973/haruspex/issues/536)
* **chat:** keep link text when a fetched page is cited ([#517](https://github.com/tmac1973/haruspex/issues/517)) ([c91a05d](https://github.com/tmac1973/haruspex/commit/c91a05d903c8b61780743fc2bcfd9b8e33f8ff5d))
* **chat:** stack the composer's icon buttons in two rows so the input keeps its width ([#546](https://github.com/tmac1973/haruspex/issues/546)) ([5cf147a](https://github.com/tmac1973/haruspex/commit/5cf147ac9b9658692939bceac212f99edf5eb616))
* **chat:** summarise a long chat in chunks that fit, and keep sending if it fails ([#477](https://github.com/tmac1973/haruspex/issues/477)) ([fb42dd3](https://github.com/tmac1973/haruspex/commit/fb42dd3348ef89bf7a51997d5c833bbd7c13dbae))
* **code:** don't send a remote turn to open_in_shell from run_command's description ([#479](https://github.com/tmac1973/haruspex/issues/479)) ([693aba0](https://github.com/tmac1973/haruspex/commit/693aba0bb2e5829134b91d3dc492928b89ba1bd5))
* **code:** drop the off-Windows Job::alive stub, which nothing calls ([#464](https://github.com/tmac1973/haruspex/issues/464)) ([02d0c7d](https://github.com/tmac1973/haruspex/commit/02d0c7deeb2932e7d648b1a8f975b4e722d8b2b1))
* **code:** gate wsl::group_alive to Windows tests, where its only callers live ([#446](https://github.com/tmac1973/haruspex/issues/446)) ([29088f9](https://github.com/tmac1973/haruspex/commit/29088f9a1d2d2e85a412463fb6f15b4d08c11b3c))
* **code:** keep make_asset in the session's folder, and let it read spilled output ([#447](https://github.com/tmac1973/haruspex/issues/447)) ([12d61dd](https://github.com/tmac1973/haruspex/commit/12d61dd1b9f37470d8281a1ebeb1a98397103b0e))
* **code:** name WSL processes and repos the way Linux does ([#444](https://github.com/tmac1973/haruspex/issues/444)) ([c8ca78e](https://github.com/tmac1973/haruspex/commit/c8ca78ede3b3e0d561bce8aaa1a2bccd3e87b491))
* **code:** no verbatim paths, CRLF kept on rewrites, APPDATA at the boundary (phase 11, M3) ([#461](https://github.com/tmac1973/haruspex/issues/461)) ([6ec8f1a](https://github.com/tmac1973/haruspex/commit/6ec8f1a9f884906977f36c3b2d87009922eba1bc))
* **code:** read Windows PowerShell's CLIXML errors as text ([#483](https://github.com/tmac1973/haruspex/issues/483)) ([a249a23](https://github.com/tmac1973/haruspex/commit/a249a23f9e494408e58e2a9eb5a93dce56a68d93))
* **code:** remove the empty &lt;repo&gt;-worktrees folder with its last worktree ([#493](https://github.com/tmac1973/haruspex/issues/493)) ([759092f](https://github.com/tmac1973/haruspex/commit/759092fde6d5b20d4796af533318fabf986dfc90))
* **code:** report out of memory when PowerShell 7 fails inside its own heap cap ([#460](https://github.com/tmac1973/haruspex/issues/460)) ([7d5e9a5](https://github.com/tmac1973/haruspex/commit/7d5e9a52f7e74e21b84fbafd8d9bac1c8e740bf9))
* **code:** say when a background process went over its memory limit ([#484](https://github.com/tmac1973/haruspex/issues/484)) ([7e1947d](https://github.com/tmac1973/haruspex/commit/7e1947d899734fc0543f49c588b3d0013b161089))
* **coding:** repair cycles inherit the last repair's diagnosis and may fix tests ([#289](https://github.com/tmac1973/haruspex/issues/289)) ([03b961a](https://github.com/tmac1973/haruspex/commit/03b961ae084bd44a9cd4cc8f19f72b1f57fe7d74))
* **coding:** tell the coding run which generated art does not exist ([#300](https://github.com/tmac1973/haruspex/issues/300)) ([2c788fe](https://github.com/tmac1973/haruspex/commit/2c788fef7f1ef4c1ad225358e5320bcfe1e04b21))
* **compaction:** keep an answer written inside an unclosed think block ([#487](https://github.com/tmac1973/haruspex/issues/487)) ([a877f69](https://github.com/tmac1973/haruspex/commit/a877f69243bb4551744037976a10db1fed2bb295))
* console errors reach the Log Viewer; "Copied." shows; shared helpers ([#322](https://github.com/tmac1973/haruspex/issues/322)) ([9f8ebb6](https://github.com/tmac1973/haruspex/commit/9f8ebb6e0b923f998b6c8b634578965307a9dca0))
* **desktop:** only hint a window target to a portal that lists one ([#310](https://github.com/tmac1973/haruspex/issues/310)) ([cb41516](https://github.com/tmac1973/haruspex/commit/cb41516547b0d73ebb06b730e61471513fe40767))
* **dev:** make dev fetches sd-server, so a pre-[#252](https://github.com/tmac1973/haruspex/issues/252) checkout builds again ([#373](https://github.com/tmac1973/haruspex/issues/373)) ([d7819d4](https://github.com/tmac1973/haruspex/commit/d7819d4a83b492f6b42f89626169b2177f92af1c))
* **drive:** return on slash commands and chat prompts, pick among matches, open Code first ([#555](https://github.com/tmac1973/haruspex/issues/555)) ([00bfc9a](https://github.com/tmac1973/haruspex/commit/00bfc9a71f0bc5ffce6a151fd2e512bda81e0e53))
* **e2e:** kill the app that spawned the sidecar, not any matching build ([#315](https://github.com/tmac1973/haruspex/issues/315)) ([9a8232c](https://github.com/tmac1973/haruspex/commit/9a8232cf4f37a765ee4ef3d83d68770e226290e4))
* **email:** say a typed password is not saved until Save is pressed ([#330](https://github.com/tmac1973/haruspex/issues/330)) ([e9a9606](https://github.com/tmac1973/haruspex/commit/e9a96064feb24c2e144fe79dec1f85e32e610bf2))
* Enter runs a fully typed /command, and the guide status says how turns run at once ([#556](https://github.com/tmac1973/haruspex/issues/556)) ([12728e4](https://github.com/tmac1973/haruspex/commit/12728e4ea32596345a4e3e0885faad554a5327ed))
* **feedback:** keep credentials out of issue reports; sturdier partial mocks ([#319](https://github.com/tmac1973/haruspex/issues/319)) ([480c2ae](https://github.com/tmac1973/haruspex/commit/480c2aeb4dd904c178321de88c2f3dede32fd139))
* **fs-write:** never overwrite a kept file; Windows-rooted paths leave the write root ([#320](https://github.com/tmac1973/haruspex/issues/320)) ([16299a0](https://github.com/tmac1973/haruspex/commit/16299a087a2d6c6d565ba897f9327cee644ea244))
* **image:** cancelling removes our own ComfyUI prompt instead of interrupting the server ([#260](https://github.com/tmac1973/haruspex/issues/260)) ([5ad71fb](https://github.com/tmac1973/haruspex/commit/5ad71fb0ebd1c960e01839b18ea78ac20d2916aa))
* **image:** retry the bundled engine's transient empty result ([#294](https://github.com/tmac1973/haruspex/issues/294)) ([9839cb1](https://github.com/tmac1973/haruspex/commit/9839cb1dc4ff27d5b02d927b5e3908cbb97f54df))
* **images:** a generated image no longer has a "localhost" caption that traps the window ([#478](https://github.com/tmac1973/haruspex/issues/478)) ([caa742b](https://github.com/tmac1973/haruspex/commit/caa742b0aab53fd68de09559d5fa6f63035c5eac))
* **image:** tile the VAE for Ming too, so 1024 img2img fits beside its weights ([#295](https://github.com/tmac1973/haruspex/issues/295)) ([fcf785a](https://github.com/tmac1973/haruspex/commit/fcf785a43d57ea61e0b4243dcb166bf2f73d0ce2))
* **jobs:** a live step says "Working…" when the run has reasoning off ([#288](https://github.com/tmac1973/haruspex/issues/288)) ([5084f7b](https://github.com/tmac1973/haruspex/commit/5084f7bb1dec95b1b8c871cc9755032e1c6b60b0))
* **jobs:** close the OpenRouter model list after a pick ([#352](https://github.com/tmac1973/haruspex/issues/352)) ([4b1b12b](https://github.com/tmac1973/haruspex/commit/4b1b12be437f47da4423fb6f83226339c1c13b52))
* **jobs:** removing a queued run takes it out of the queue, so it never starts ([#275](https://github.com/tmac1973/haruspex/issues/275)) ([d33e3cc](https://github.com/tmac1973/haruspex/commit/d33e3ccee1c5f53898c42d82f94aaaa723d02ec0))
* **jobs:** research steps finish their answer instead of failing at the response limit ([#277](https://github.com/tmac1973/haruspex/issues/277)) ([2181869](https://github.com/tmac1973/haruspex/commit/21818694bb60a4a3d3014f7a49bea3544270f0a6))
* **logging:** keep URLs and paths out of console errors; lint for unforwarded console calls ([#498](https://github.com/tmac1973/haruspex/issues/498)) ([c47a08d](https://github.com/tmac1973/haruspex/commit/c47a08d4daaa54521552975fd4277aa824033cd4))
* **logging:** redact URLs and keep tool results out of the debug log ([#533](https://github.com/tmac1973/haruspex/issues/533)) ([a049942](https://github.com/tmac1973/haruspex/commit/a049942830827fa646e116699493e117dc19a1b1))
* **mcp:** let setup sign-ins open a browser ([#345](https://github.com/tmac1973/haruspex/issues/345)) ([01eacc0](https://github.com/tmac1973/haruspex/commit/01eacc00204c551fda8fe4a176a79cd54e03aeaf))
* **mcp:** start a custom MCP server whose folder doesn't exist yet ([#480](https://github.com/tmac1973/haruspex/issues/480)) ([4f2e3f5](https://github.com/tmac1973/haruspex/commit/4f2e3f51dea9342558f2daa802bb1ed304013336))
* openrouter search, dev images, ComfyUI progress, remote profiles ([#418](https://github.com/tmac1973/haruspex/issues/418)) ([d1eaaac](https://github.com/tmac1973/haruspex/commit/d1eaaac2989ac592e9bb7963e8605f8b17ad2e21))
* **owner:** restarting the API on the same port no longer fails ([#437](https://github.com/tmac1973/haruspex/issues/437)) ([f494809](https://github.com/tmac1973/haruspex/commit/f49480928b69bfc6eeea9c424ad88d315723a94d))
* **packaging:** namespace bundled sidecars so installs don't claim system paths ([#282](https://github.com/tmac1973/haruspex/issues/282)) ([e34d884](https://github.com/tmac1973/haruspex/commit/e34d8849aa13b20d1f735b491b05c3ccf23f917b))
* recover poisoned mutexes instead of cascading panics ([#321](https://github.com/tmac1973/haruspex/issues/321)) ([2bf89ce](https://github.com/tmac1973/haruspex/commit/2bf89ce6a56492acacae5f2d463e3d9f24345a14))
* **release:** anchor release-please to the 0.2.3 release commit ([#291](https://github.com/tmac1973/haruspex/issues/291)) ([7cac7d0](https://github.com/tmac1973/haruspex/commit/7cac7d06cd888eb4db2fcc3a7765ce1b6f1f97e5))
* **release:** build the AppImage with sd-server, and a release-test pass on all three machines ([#554](https://github.com/tmac1973/haruspex/issues/554)) ([eef25d8](https://github.com/tmac1973/haruspex/commit/eef25d82794f406193eed66ed11a77c80a7240db)), closes [#553](https://github.com/tmac1973/haruspex/issues/553)
* **release:** fetch sd-server, and guard against an unfetched sidecar ([#285](https://github.com/tmac1973/haruspex/issues/285)) ([7db7c0f](https://github.com/tmac1973/haruspex/commit/7db7c0f082a1ca5c4555448cfc5f11050a2da622))
* **release:** install unzip in the Linux build container ([#287](https://github.com/tmac1973/haruspex/issues/287)) ([a888bc3](https://github.com/tmac1973/haruspex/commit/a888bc3df5ccfc92ff30aaf42b81223875890f9c))
* **release:** put last-release-sha where release-please reads it ([#292](https://github.com/tmac1973/haruspex/issues/292)) ([15dbd36](https://github.com/tmac1973/haruspex/commit/15dbd36043cda924d821c6a3fc71e60776b5ae01))
* **release:** resolve the sd-server asset reliably, and stop fail-fast ([#286](https://github.com/tmac1973/haruspex/issues/286)) ([cc072da](https://github.com/tmac1973/haruspex/commit/cc072da7e81ebf5f59c82ec3f82576c039e4f1b8))
* **remote:** one QR at a time in guest chat, and a cookie a camera app keeps ([#525](https://github.com/tmac1973/haruspex/issues/525)) ([5cca39c](https://github.com/tmac1973/haruspex/commit/5cca39c83db84644d5c623f27f57b0e125459329))
* **remote:** restarting remote chat on the same port no longer fails ([#443](https://github.com/tmac1973/haruspex/issues/443)) ([f387a79](https://github.com/tmac1973/haruspex/commit/f387a794337f66a4e0828c4320c48be33aeef89c))
* **runners:** print the hostname, and the default route's address ([#272](https://github.com/tmac1973/haruspex/issues/272)) ([570621e](https://github.com/tmac1973/haruspex/commit/570621e12bfbc1892e94f9f02b34842cec8e8916))
* **sandbox:** pin the pyodide loader to the runtime fetch-pyodide.sh vendors ([#515](https://github.com/tmac1973/haruspex/issues/515)) ([e0ddacd](https://github.com/tmac1973/haruspex/commit/e0ddacd8550045442ce71d378e5b7e3041e23d3a))
* **sandbox:** tell the model which files the workdir sync skipped ([#501](https://github.com/tmac1973/haruspex/issues/501)) ([7614137](https://github.com/tmac1973/haruspex/commit/7614137fceb39f899cd8a4e12271c928d3517f46))
* **secrets:** a keychain probe of its own each launch ([#462](https://github.com/tmac1973/haruspex/issues/462)) ([c40d697](https://github.com/tmac1973/haruspex/commit/c40d697910fe076872ecd193cf456da469a03adf))
* **secrets:** never keep a secret in the settings; wrap the file key with dpapi on windows ([#520](https://github.com/tmac1973/haruspex/issues/520)) ([981c564](https://github.com/tmac1973/haruspex/commit/981c56420533bdc48d25638a9ec8fc85b73bee55))
* **secrets:** never send an account password to the webview; record why api keys stay readable ([#527](https://github.com/tmac1973/haruspex/issues/527)) ([bfa9fa2](https://github.com/tmac1973/haruspex/commit/bfa9fa2cd741880677acf6cbcd0a7293ac2c3870))
* **security:** one IP classifier for the SSRF guards, keep the shell boundary under an ancestor root, never return a Google refresh token ([#532](https://github.com/tmac1973/haruspex/issues/532)) ([d3189c2](https://github.com/tmac1973/haruspex/commit/d3189c271e3f811f2a16751bc07c47bb5e1223ab))
* **security:** redact third-party text in errors and logs; gather haruspex's env vars ([#528](https://github.com/tmac1973/haruspex/issues/528)) ([c0932f2](https://github.com/tmac1973/haruspex/commit/c0932f2c0a7ab83f1a81606a685822e17bb98b87))
* **security:** tighten the app CSP; serve interactive plots from their own scheme ([#331](https://github.com/tmac1973/haruspex/issues/331)) ([d938b96](https://github.com/tmac1973/haruspex/commit/d938b96697e74c2afa8a1d4d788ad23a11bd60b7))
* **security:** web fetches resolve names through a public-only resolver; redact the diagnostics bundle ([#548](https://github.com/tmac1973/haruspex/issues/548)) ([66e7a0d](https://github.com/tmac1973/haruspex/commit/66e7a0d649ed83e5c9778c2b7c68a03523c370cc))
* **server:** lock llama-server to the webview with a per-run key ([#403](https://github.com/tmac1973/haruspex/issues/403)) ([bb73173](https://github.com/tmac1973/haruspex/commit/bb7317330808c57369bda0823c6c60dd4343bbb8))
* **settings:** warn when a pasted API key has a space in it ([#332](https://github.com/tmac1973/haruspex/issues/332)) ([14011e5](https://github.com/tmac1973/haruspex/commit/14011e5bc3ebd823779b367902d6ae087516c7b3))
* **setup:** size a Mac's context to its memory, skip models already on disk, keep the system prompt out of the context fit ([#541](https://github.com/tmac1973/haruspex/issues/541)) ([8af7c42](https://github.com/tmac1973/haruspex/commit/8af7c420b20c55571937fc987b7812678ebca990))
* **setup:** tell integrated graphics apart by what llama.cpp sees, not by name ([#492](https://github.com/tmac1973/haruspex/issues/492)) ([4dfd9dc](https://github.com/tmac1973/haruspex/commit/4dfd9dc1ee25c6af828637e8c52d5a6466e3d107))
* **shell:** don't kill a WSL tab's wsl.exe while its distro boots ([#450](https://github.com/tmac1973/haruspex/issues/450)) ([a7d6b27](https://github.com/tmac1973/haruspex/commit/a7d6b275a4fb89aaffd9d843d4d61cb21f25ee2f))
* **shell:** keep the terminal's live state out of the system prompt ([#490](https://github.com/tmac1973/haruspex/issues/490)) ([0e3522b](https://github.com/tmac1973/haruspex/commit/0e3522bbd8ed2152eade601a755c58cf2d7a4c88))
* **shell:** report lines fish rejects instead of hanging code mode ([#342](https://github.com/tmac1973/haruspex/issues/342)) ([082edc9](https://github.com/tmac1973/haruspex/commit/082edc9d478909f528d40a4c035a1b739af2ca2e))
* **shell:** the Shell assistant can ask a multiple-choice question in the modal ([#307](https://github.com/tmac1973/haruspex/issues/307)) ([7a12bce](https://github.com/tmac1973/haruspex/commit/7a12bce8a62f4677f981aa61e1921f221e76da8b))
* **sidecars:** sidecars die with the app, and a port is only freed from our own process ([#253](https://github.com/tmac1973/haruspex/issues/253)) ([de2a918](https://github.com/tmac1973/haruspex/commit/de2a918faf21e6ed86952598cc2bcb86c4ab383d))
* **skills:** follow symlinked AGENTS.md and skill folders in a WSL repo ([#449](https://github.com/tmac1973/haruspex/issues/449)) ([5d6cd38](https://github.com/tmac1973/haruspex/commit/5d6cd38acd83c8170d8b90b0e1587b2fb1f952e6))
* **skills:** keep a slash skill's reply on its own terms ([#362](https://github.com/tmac1973/haruspex/issues/362)) ([05f529d](https://github.com/tmac1973/haruspex/commit/05f529d7220a4dc36b734554d5e6a771cb4d32d7))
* **skills:** show the AGENTS.md badge as soon as /init saves the file ([#372](https://github.com/tmac1973/haruspex/issues/372)) ([8a9093d](https://github.com/tmac1973/haruspex/commit/8a9093da8bdd0f7eea69612d273a93e24ad3aa4c))
* **ui:** point stale Settings paths at the sections that exist ([#377](https://github.com/tmac1973/haruspex/issues/377)) ([d7607aa](https://github.com/tmac1973/haruspex/commit/d7607aa5ec49f44d2e2b7970d490dbfb12d8bbb3))
* **windows:** open editor, detached Code and Shell windows on Windows ([#442](https://github.com/tmac1973/haruspex/issues/442)) ([fa9c0c9](https://github.com/tmac1973/haruspex/commit/fa9c0c931b2bbfd3f529888ec39901cae3680003))


### Performance Improvements

* **email:** list from headers and a short preview, bound every call, and make reads cancellable ([#264](https://github.com/tmac1973/haruspex/issues/264)) ([e864b53](https://github.com/tmac1973/haruspex/commit/e864b53f4fde66260082e790fd0c139db7d9129d))


### Code Refactoring

* **composers:** share pending images, history recall, drag-resize, transcript follow and code-path clicks ([#540](https://github.com/tmac1973/haruspex/issues/540)) ([f1187be](https://github.com/tmac1973/haruspex/commit/f1187be09f798083056f81c92b505a6b122fc870))
* **image:** drop the sd-server sidecar probe ([#284](https://github.com/tmac1973/haruspex/issues/284)) ([e8dd0dc](https://github.com/tmac1973/haruspex/commit/e8dd0dc03a42c1005ede4349cc86a49b63361d00))
* import src/lib through #lib instead of the deprecated $lib alias ([#341](https://github.com/tmac1973/haruspex/issues/341)) ([8bbe3a2](https://github.com/tmac1973/haruspex/commit/8bbe3a288968749d2776c4c66739039e8302a2c8))
* one import style for src/lib, literal IPC names, and smaller consistency fixes ([#499](https://github.com/tmac1973/haruspex/issues/499)) ([a409871](https://github.com/tmac1973/haruspex/commit/a40987166fb692ead0eee20bea0e46cc0dddb248))
* one open-in-browser helper, lint for floating promises, lock_or_recover everywhere ([#535](https://github.com/tmac1973/haruspex/issues/535)) ([63d1813](https://github.com/tmac1973/haruspex/commit/63d1813fb1d33dff8579377601e503f3191d0224))
* one source for image licences, VAEs and the set download ([#324](https://github.com/tmac1973/haruspex/issues/324)) ([1c0e039](https://github.com/tmac1973/haruspex/commit/1c0e03975123324ff8d8757690146eb6328708d1))
* redact secrets from Debug output ([#316](https://github.com/tmac1973/haruspex/issues/316)) ([9728d8b](https://github.com/tmac1973/haruspex/commit/9728d8b1f379ecdb161c3779a2941d98b49d79a4))
* **rust:** one sidecar start, one kill helper, time_util and ruff helpers ([#539](https://github.com/tmac1973/haruspex/issues/539)) ([eabe663](https://github.com/tmac1973/haruspex/commit/eabe663eeeafae52b673d16e2474c3739cd54067))
* share schedule labels, account secrets, read-only job tools and the plan folder; read data: without a space ([#538](https://github.com/tmac1973/haruspex/issues/538)) ([a5bf983](https://github.com/tmac1973/haruspex/commit/a5bf98375ab279beb280561f46c052d87a4e048b))
* share sidecar health, readiness and library-path helpers ([#317](https://github.com/tmac1973/haruspex/issues/317)) ([f70b4ce](https://github.com/tmac1973/haruspex/commit/f70b4ce6fd30043fefa0eceebdbd629d7dbfc5c7))
* **web:** one set of markdown styles, and no unused chunks in the web bundle ([#476](https://github.com/tmac1973/haruspex/issues/476)) ([24be59f](https://github.com/tmac1973/haruspex/commit/24be59f2c0bef79c3f61ee654b81a56a605a216b))


### Documentation

* **claude:** track outstanding work in github issues ([#392](https://github.com/tmac1973/haruspex/issues/392)) ([5bada6c](https://github.com/tmac1973/haruspex/commit/5bada6ca90a53c476c5cd0e6598d73ee06d94df1))
* **email:** drop the read-only / Phase 10.1 wording from the code ([#270](https://github.com/tmac1973/haruspex/issues/270)) ([1609bec](https://github.com/tmac1973/haruspex/commit/1609bec88302f2389b76bc81de2cf7627521a9b8))
* **google:** one scope justification for both scopes ([#370](https://github.com/tmac1973/haruspex/issues/370)) ([fefbcd0](https://github.com/tmac1973/haruspex/commit/fefbcd0bbb73c2e4a408adaaac32bf188325fd7d))
* **guide:** write the user guide ([#376](https://github.com/tmac1973/haruspex/issues/376)) ([f4b755e](https://github.com/tmac1973/haruspex/commit/f4b755ee3979fee44ad816cf219a4c95df118e4c))
* **image:** pin the ComfyUI venv's Python, and a current ROCm index ([#299](https://github.com/tmac1973/haruspex/issues/299)) ([54bcf27](https://github.com/tmac1973/haruspex/commit/54bcf27b2e3ae9b891fc1acf654f5dc9499bca95))
* **image:** set up a ComfyUI server for Haruspex to use remotely ([#298](https://github.com/tmac1973/haruspex/issues/298)) ([6803cdc](https://github.com/tmac1973/haruspex/commit/6803cdcd8bab6e35e0c49839112a071d89fc8594))
* **image:** the remote ComfyUI setup is verified end to end ([#302](https://github.com/tmac1973/haruspex/issues/302)) ([6d0274b](https://github.com/tmac1973/haruspex/commit/6d0274b270403f3ef133051afcd76c4c06b27aa4))
* **mcp:** say the Playwright browser takes 400 MB on disk ([#526](https://github.com/tmac1973/haruspex/issues/526)) ([02ccbc1](https://github.com/tmac1973/haruspex/commit/02ccbc1f139a9abeb935d4463ab5b1628c0ec7ca))
* **plan:** add shell session, fish shell and asset size items to futures ([#313](https://github.com/tmac1973/haruspex/issues/313)) ([326e522](https://github.com/tmac1973/haruspex/commit/326e522d316027ee987c2bbb4aa837ea9d6c6051))
* **plan:** close misc_futures for the 0.2.4 release ([#312](https://github.com/tmac1973/haruspex/issues/312)) ([d28bcdd](https://github.com/tmac1973/haruspex/commit/d28bcddd1efb3875435219c6d573a01260a59384))
* **plan:** code tab implementation plan ([#399](https://github.com/tmac1973/haruspex/issues/399)) ([021371d](https://github.com/tmac1973/haruspex/commit/021371d4e025943317a1d579db10f8ae1008f3eb))
* **plan:** Haruspex answers questions about itself ([#374](https://github.com/tmac1973/haruspex/issues/374)) ([197d0c5](https://github.com/tmac1973/haruspex/commit/197d0c5038b8fc8c0d6d1f97a614bdc3c35a9b36))
* **plan:** mark code tab phase 10 (Windows via WSL) done ([#441](https://github.com/tmac1973/haruspex/issues/441)) ([1f33eed](https://github.com/tmac1973/haruspex/commit/1f33eedbcb1a60860bbedb8f59355a959d551af0))
* **plan:** move the remote API phone app to futures ([#436](https://github.com/tmac1973/haruspex/issues/436)) ([3f45eee](https://github.com/tmac1973/haruspex/commit/3f45eee256a02d2e8c3ebd3f0b89c80065aad169))
* **plan:** phase 12 audit measurement — nothing crosses at 256K ([#276](https://github.com/tmac1973/haruspex/issues/276)) ([d96cc85](https://github.com/tmac1973/haruspex/commit/d96cc85131fed498dee381fd49a1ae743745971e))
* **plan:** phase 12 coding measurement — nothing crosses; the measurement is complete ([#279](https://github.com/tmac1973/haruspex/issues/279)) ([86aa672](https://github.com/tmac1973/haruspex/commit/86aa672c5e8216123f3f97f18ffc534f8b08c6e2))
* **plan:** phase 12 research measurement — nothing crosses; run 94's failure was the response cap ([#278](https://github.com/tmac1973/haruspex/issues/278)) ([ce477ec](https://github.com/tmac1973/haruspex/commit/ce477ecb5b065d5b4c700ae4cd31e667ec46e20d))
* **plan:** phase 15 — the bundled image engine on another machine, and OpenAI-images-API servers ([#271](https://github.com/tmac1973/haruspex/issues/271)) ([5ac004c](https://github.com/tmac1973/haruspex/commit/5ac004cc02a54fad383f95e14d3df0f4b2cbf189))
* **plan:** phase 16 part F, a frame smoke test for graphical projects ([#306](https://github.com/tmac1973/haruspex/issues/306)) ([97c230c](https://github.com/tmac1973/haruspex/commit/97c230ce1c8a8a0c2b9683fe7a03a33899c6b25d))
* **plan:** phase 16, faster coding runs ([#280](https://github.com/tmac1973/haruspex/issues/280)) ([c51f531](https://github.com/tmac1973/haruspex/commit/c51f531817504d6bd0bc4c233d9df28a53bff5ea))
* **plan:** phase 17, code-drawn textures with tile variants ([#303](https://github.com/tmac1973/haruspex/issues/303)) ([3a0d67c](https://github.com/tmac1973/haruspex/commit/3a0d67c39d645d7de551492ad42d0b78621e35c6))
* **plan:** planning skills for guided planning ([#365](https://github.com/tmac1973/haruspex/issues/365)) ([32b1766](https://github.com/tmac1973/haruspex/commit/32b1766fbedb28b131a055d52a52adaa13d69070))
* **plan:** remote API implementation plan ([#423](https://github.com/tmac1973/haruspex/issues/423)) ([6a8f5c0](https://github.com/tmac1973/haruspex/commit/6a8f5c06be64a426131bab9e48e201731392a1ce))
* **plan:** remote API phase 2 in full, and throttling ruled out ([#428](https://github.com/tmac1973/haruspex/issues/428)) ([1d40417](https://github.com/tmac1973/haruspex/commit/1d40417a9b76340295f1199c05bbcdc5da8780ba))
* **plan:** rewrite phase 10 as a self-contained brief for the WSL port ([#425](https://github.com/tmac1973/haruspex/issues/425)) ([1cbc705](https://github.com/tmac1973/haruspex/commit/1cbc705199e07294a46d7a90c0e90255505bf4c2))
* **plan:** skills, slash commands and AGENTS.md ([#354](https://github.com/tmac1973/haruspex/issues/354)) ([be4d70e](https://github.com/tmac1973/haruspex/commit/be4d70e4430c706f7cd4dd4cacf03e8a41206d31))
* public site with home page, privacy policy and terms ([#348](https://github.com/tmac1973/haruspex/issues/348)) ([c39eb9e](https://github.com/tmac1973/haruspex/commit/c39eb9e2d9e23572a7313ed26f46eaa816369c71))
* **readme:** bring it up to date with this week's features ([#269](https://github.com/tmac1973/haruspex/issues/269)) ([eec3775](https://github.com/tmac1973/haruspex/commit/eec3775f0e781b1d3ea236eec1ed741d9f6d34e0))
* **readme:** build the installers from source as an alternative to a release ([#557](https://github.com/tmac1973/haruspex/issues/557)) ([13dae00](https://github.com/tmac1973/haruspex/commit/13dae0093d0da87a3c299703247be853eea8c306))
* **readme:** cover skills, AGENTS.md, /init, planning skills and the memory limit ([#375](https://github.com/tmac1973/haruspex/issues/375)) ([1ef3678](https://github.com/tmac1973/haruspex/commit/1ef3678980b09844405e3816fd0c305a3aa9f365))
* **readme:** point the feature details at the user guide ([#387](https://github.com/tmac1973/haruspex/issues/387)) ([e00f227](https://github.com/tmac1973/haruspex/commit/e00f2270dd451396dd5e8d3f73b52548c16c12c5))
* say Haruspex can use your own server or OpenRouter, not only a local model ([#458](https://github.com/tmac1973/haruspex/issues/458)) ([b2d5450](https://github.com/tmac1973/haruspex/commit/b2d545095fa1ab6e63660e2868235ca879fe452e))
* say the Code tab can look things up on the web ([#516](https://github.com/tmac1973/haruspex/issues/516)) ([bfac011](https://github.com/tmac1973/haruspex/commit/bfac01195e6f70cc927d58bb8fb0966d9ea9ff0b))
* **site:** describe how the privacy policy protects sensitive data ([#550](https://github.com/tmac1973/haruspex/issues/550)) ([95c579b](https://github.com/tmac1973/haruspex/commit/95c579bac415548b16a1085dcc036e790be3720c))
* **site:** move the public site to haruspex.spronglehump.com ([#451](https://github.com/tmac1973/haruspex/issues/451)) ([b004552](https://github.com/tmac1973/haruspex/commit/b0045527db0cbbc9e90638d19fbb7fdebe740bec)), closes [#388](https://github.com/tmac1973/haruspex/issues/388)
* **testing:** list the audit spec and the real path of the e2e config ([#551](https://github.com/tmac1973/haruspex/issues/551)) ([bd1c2bd](https://github.com/tmac1973/haruspex/commit/bd1c2bd5e491c0d9857f69c95235f175cb4232e2))

## [0.2.2](https://github.com/tmac1973/haruspex/compare/v0.2.1...v0.2.2) (2026-09-21)


### Features

* **jobs:** set up a plan and a build, go to bed, wake up to a testable project ([#250](https://github.com/tmac1973/haruspex/issues/250)) ([f00885b](https://github.com/tmac1973/haruspex/commit/f00885ba7681d756c583418ae019c75616fbfa56))

## [0.2.1](https://github.com/tmac1973/haruspex/compare/v0.2.0...v0.2.1) (2026-09-19)


### Features

* **jobs:** let guided planning and coding preflight research the web ([#246](https://github.com/tmac1973/haruspex/issues/246)) ([187e18f](https://github.com/tmac1973/haruspex/commit/187e18f919f46f59869745c58ad5acfef419bacb))


### Bug Fixes

* **api:** fold a thread's leading system note into the system prompt ([#244](https://github.com/tmac1973/haruspex/issues/244)) ([29ef9e6](https://github.com/tmac1973/haruspex/commit/29ef9e6c0e390c4a5213bdbf05d186a3d5c79e8c))
* **search:** repair the auto rotation — HTTP/2, Yahoo's cookie gate, and Bing's decoy SERPs ([#248](https://github.com/tmac1973/haruspex/issues/248)) ([4332796](https://github.com/tmac1973/haruspex/commit/43327963aa56c9b600b6ee256480165e64af4a2a))
* **shell:** let the file tools reach in-distro paths in WSL sessions ([#247](https://github.com/tmac1973/haruspex/issues/247)) ([5c6e6e1](https://github.com/tmac1973/haruspex/commit/5c6e6e1dd2a0920a4ab20f449e82151bec9d19d5))
* **shell:** restore command capture when the user opens a shell by hand ([#245](https://github.com/tmac1973/haruspex/issues/245)) ([3c1e1b0](https://github.com/tmac1973/haruspex/commit/3c1e1b03264cfc9ecd2b1c78cb37bc4804890e1e))

## [0.2.0](https://github.com/tmac1973/haruspex/compare/v0.1.61...v0.2.0) (2026-09-08)


### ⚠ BREAKING CHANGES

* relicense from MIT to GPL-3.0-or-later ([#220](https://github.com/tmac1973/haruspex/issues/220))

### Features

* **inference:** 16 GB tier refresh, projector in system RAM, VRAM accounting fixes ([#224](https://github.com/tmac1973/haruspex/issues/224)) ([288019d](https://github.com/tmac1973/haruspex/commit/288019d67d6dcbe5f41b2d6e2ca5dec3ecc7dbe5))
* inline images in chat answers ([#221](https://github.com/tmac1973/haruspex/issues/221)) ([87b43f1](https://github.com/tmac1973/haruspex/commit/87b43f1a5b09d9af168dde535a489e304d1bfc1c))
* integrations expansion — MCP servers, screen capture, CalDAV/CardDAV ([#237](https://github.com/tmac1973/haruspex/issues/237)) ([4b1d058](https://github.com/tmac1973/haruspex/commit/4b1d0585ab3a1f4587ed011f7272f9543a163459))
* **mcp:** handle tools/list_changed so a server can change its toolset ([#241](https://github.com/tmac1973/haruspex/issues/241)) ([1e0c3ad](https://github.com/tmac1973/haruspex/commit/1e0c3ade3b4d0bf30b2e799c499a2e2688d7ce28))
* **models:** drive Gemma 4 12B's MTP head from Unsloth's sibling drafter ([#231](https://github.com/tmac1973/haruspex/issues/231)) ([94e8249](https://github.com/tmac1973/haruspex/commit/94e824969d5c3812c24d5461543b29cc1c03fdcb))
* **models:** put Gemma 4 12B on the 16 GB tier ([#230](https://github.com/tmac1973/haruspex/issues/230)) ([530aab5](https://github.com/tmac1973/haruspex/commit/530aab5f99a04cf8029832d383d879df3c5156ac))
* **shell:** persist code-mode sessions across restarts ([#232](https://github.com/tmac1973/haruspex/issues/232)) ([698f6ee](https://github.com/tmac1973/haruspex/commit/698f6eebfa0069ae53aca77933c168f2f53d032a))


### Bug Fixes

* **agent:** give one answer to "when should I search?", not two ([#223](https://github.com/tmac1973/haruspex/issues/223)) ([4667f4a](https://github.com/tmac1973/haruspex/commit/4667f4ab3fbff7f44b7606dc20f3a09a8cf622f1))
* **agent:** honour the configured response ceiling without starving the prompt ([#233](https://github.com/tmac1973/haruspex/issues/233)) ([82278dd](https://github.com/tmac1973/haruspex/commit/82278dd2906f6749e8f23cbca45bd3580cf42ebd))
* **inference:** ship medium reasoning effort instead of the model's own ([#229](https://github.com/tmac1973/haruspex/issues/229)) ([605441a](https://github.com/tmac1973/haruspex/commit/605441a115149fabfec32d1cddddf9ca7f634a40))
* **mcp:** make the companion servers installable, and install Godot's addon ([#238](https://github.com/tmac1973/haruspex/issues/238)) ([1dd839f](https://github.com/tmac1973/haruspex/commit/1dd839f3f484dab7cf20b13f244b3d87ce767676))
* **mcp:** offer MCP tools in Code mode, not just Chat ([#240](https://github.com/tmac1973/haruspex/issues/240)) ([a3de206](https://github.com/tmac1973/haruspex/commit/a3de206ed7889f89c6786b3c2a71159a51f7f325))
* **remote:** stop the speech test depending on whether the app is running ([#222](https://github.com/tmac1973/haruspex/issues/222)) ([856efe5](https://github.com/tmac1973/haruspex/commit/856efe5e78b826bad7758be92effa20b0182de25))
* **sandbox:** pre-bundle pyodide so the first Python run stops reloading the UI ([#239](https://github.com/tmac1973/haruspex/issues/239)) ([fc30ed1](https://github.com/tmac1973/haruspex/commit/fc30ed1cb3e1e596efea43b09431deb35ffa71bf))
* **settings:** close the settings overlay when opening the setup wizard ([#227](https://github.com/tmac1973/haruspex/issues/227)) ([363bab4](https://github.com/tmac1973/haruspex/commit/363bab4a2e3d25c5d92024b93d0ce2ea2dc1472f))
* **shell:** stop the agent editing local files while the terminal is on a remote host ([#242](https://github.com/tmac1973/haruspex/issues/242)) ([db6929f](https://github.com/tmac1973/haruspex/commit/db6929f14a35dec0695b51683c90b7523d40522a))
* **ui:** open a clicked link once instead of once per remount ([#234](https://github.com/tmac1973/haruspex/issues/234)) ([618529f](https://github.com/tmac1973/haruspex/commit/618529f3ac36ef71e8e9b28bf92e1826ab4f4c46))


### Documentation

* bring the hardware table in line with the current model lineup ([#228](https://github.com/tmac1973/haruspex/issues/228)) ([10ab7d6](https://github.com/tmac1973/haruspex/commit/10ab7d699b87fcaf9ba358038e5d1eca89c4b261))
* **plan:** integrations-expansion plan, and archive the completed plans ([#235](https://github.com/tmac1973/haruspex/issues/235)) ([186a8a8](https://github.com/tmac1973/haruspex/commit/186a8a8a9d7c112cfc166a3c9d6c30e3f3d23073))
* **plan:** revise the integrations-expansion plan ([#236](https://github.com/tmac1973/haruspex/issues/236)) ([25549ef](https://github.com/tmac1973/haruspex/commit/25549ef76776c41a414c46b9323fce36e0938362))
* refresh the README for everything added since 0.1.55 ([#218](https://github.com/tmac1973/haruspex/issues/218)) ([428a339](https://github.com/tmac1973/haruspex/commit/428a3391ef537a24b3f391bafa050fd4b246d690))
* rewrite the intro and tighten wording throughout the README ([#225](https://github.com/tmac1973/haruspex/issues/225)) ([47d6eb4](https://github.com/tmac1973/haruspex/commit/47d6eb49adf2c700989b79cd2e704f99b15feef7))


### Miscellaneous Chores

* relicense from MIT to GPL-3.0-or-later ([#220](https://github.com/tmac1973/haruspex/issues/220)) ([2907d37](https://github.com/tmac1973/haruspex/commit/2907d37a9b58941609f8b7fb5fe11e635efbc061))

## [0.1.61](https://github.com/tmac1973/haruspex/compare/v0.1.60...v0.1.61) (2026-08-30)


### Features

* **jobs:** keep the machine awake while a job run is in flight ([#216](https://github.com/tmac1973/haruspex/issues/216)) ([a42bd8a](https://github.com/tmac1973/haruspex/commit/a42bd8aed389298e89c3b4afd3127fc032297438))

## [0.1.60](https://github.com/tmac1973/haruspex/compare/v0.1.59...v0.1.60) (2026-08-29)


### Features

* agentic memory — extract, store and recall facts across chats, fully on-device ([#209](https://github.com/tmac1973/haruspex/issues/209)) ([8fad87f](https://github.com/tmac1973/haruspex/commit/8fad87f5c4a681a19eee54317e3e5f3ea06807fb))
* jobs tab: unsaved-edit guard, list lock during runs, and schedules only where they work ([#208](https://github.com/tmac1973/haruspex/issues/208)) ([c532fdc](https://github.com/tmac1973/haruspex/commit/c532fdc7cc9ce82c24094a78a75a5731d6dab4e2))
* **memory:** let the user ask the assistant to remember something ([#213](https://github.com/tmac1973/haruspex/issues/213)) ([7936c97](https://github.com/tmac1973/haruspex/commit/7936c9700f4b19b45e82063e6cefb18343b5e286))
* open a chat conversation in a new shell tab ([#210](https://github.com/tmac1973/haruspex/issues/210)) ([75d4d2b](https://github.com/tmac1973/haruspex/commit/75d4d2b4dd1b881e233d30ce414929e18be9adb9))


### Bug Fixes

* **shell:** make paste and context capture aware of in-flight commands ([#211](https://github.com/tmac1973/haruspex/issues/211)) ([8573952](https://github.com/tmac1973/haruspex/commit/8573952d63df1850eb76f889637696b0ced49c8f))

## [0.1.59](https://github.com/tmac1973/haruspex/compare/v0.1.58...v0.1.59) (2026-08-20)


### Features

* bring Bing back into the search rotation ([#203](https://github.com/tmac1973/haruspex/issues/203)) ([09c213b](https://github.com/tmac1973/haruspex/commit/09c213b676ddb52a10ad88d8e1d87305c2f92a12))
* browser-assisted search ([#204](https://github.com/tmac1973/haruspex/issues/204)) ([ccc4ab0](https://github.com/tmac1973/haruspex/commit/ccc4ab0891c89b3a2c79cca573c6f55957b50e21))
* per-phase token accounting and a thinking panel that stays open ([#200](https://github.com/tmac1973/haruspex/issues/200)) ([528e8be](https://github.com/tmac1973/haruspex/commit/528e8be83add6ddda34ca6940e08478e34ce2f88))
* refresh the local model lineup and add reasoning-effort controls ([#199](https://github.com/tmac1973/haruspex/issues/199)) ([093b91f](https://github.com/tmac1973/haruspex/commit/093b91f1ccab8c131f974e775667e05bb221da54))
* remote web chat — serve a limited chat client to your network ([#205](https://github.com/tmac1973/haruspex/issues/205)) ([f01a5c6](https://github.com/tmac1973/haruspex/commit/f01a5c6a8c47f39b6b024b2151fe7041509a171d))


### Bug Fixes

* drop Startpage and Mojeek from search rotation, detect bot walls generically ([#201](https://github.com/tmac1973/haruspex/issues/201)) ([8e9559a](https://github.com/tmac1973/haruspex/commit/8e9559a1e5c611951e57f166ac6548343c84b737))
* require a small page before calling something a bot challenge ([#202](https://github.com/tmac1973/haruspex/issues/202)) ([b38c871](https://github.com/tmac1973/haruspex/commit/b38c8710fca805313a187afffdd162426c1a5381))

## [0.1.58](https://github.com/tmac1973/haruspex/compare/v0.1.57...v0.1.58) (2026-08-16)


### Features

* declutter the job editors, pick the plan dir, suggest commands ([#197](https://github.com/tmac1973/haruspex/issues/197)) ([6664bde](https://github.com/tmac1973/haruspex/commit/6664bdea399e9b88c1c381bb0022cc3fb6672269))
* give each autonomous-coding run its own working branch ([#194](https://github.com/tmac1973/haruspex/issues/194)) ([4477340](https://github.com/tmac1973/haruspex/commit/44773409717f8a7e5e348d51755edaf379ea5c5a))
* per-job reasoning and sampling controls ([#195](https://github.com/tmac1973/haruspex/issues/195)) ([601d667](https://github.com/tmac1973/haruspex/commit/601d667a26919006de616d5e2a49c14f3f508d1f))
* show reasoning and context usage during a job run ([#196](https://github.com/tmac1973/haruspex/issues/196)) ([2c6ffba](https://github.com/tmac1973/haruspex/commit/2c6ffba62090916d1b7a89d7f27eb7f7fc14e666))


### Bug Fixes

* strip AppImage-leaked Python env vars from spawned children ([#193](https://github.com/tmac1973/haruspex/issues/193)) ([56dd903](https://github.com/tmac1973/haruspex/commit/56dd90300621f8d03e9523c54ffa7afd3ba0a176))

## [0.1.57](https://github.com/tmac1973/haruspex/compare/v0.1.56...v0.1.57) (2026-07-22)


### Features

* phase-boundary verification, runner-executed, with repair cycles ([#190](https://github.com/tmac1973/haruspex/issues/190)) ([baafee4](https://github.com/tmac1973/haruspex/commit/baafee4f0b43bff1554a70b4f160e172c524f016))
* settle the autonomous-coding verification contract in preflight ([#188](https://github.com/tmac1973/haruspex/issues/188)) ([a6e3c25](https://github.com/tmac1973/haruspex/commit/a6e3c25ab0ad63561d0cc19d4fa1fef22e1884c2))


### Bug Fixes

* debug-log digests + guided-planning phase-file validation ([#186](https://github.com/tmac1973/haruspex/issues/186)) ([a03a4fa](https://github.com/tmac1973/haruspex/commit/a03a4fadb3e6148afa3dc0fc167a523f07e5f87a))
* stop truncated tool calls corrupting written files ([#187](https://github.com/tmac1973/haruspex/issues/187)) ([04db30c](https://github.com/tmac1973/haruspex/commit/04db30cac387573c4e7b3d73bdb58b344fb81ef7))


### Documentation

* track the futures list in-repo ([#191](https://github.com/tmac1973/haruspex/issues/191)) ([9cf9839](https://github.com/tmac1973/haruspex/commit/9cf9839ab79a7549bf652c2097ea48366b57064d))

## [0.1.56](https://github.com/tmac1973/haruspex/compare/v0.1.55...v0.1.56) (2026-07-17)


### Bug Fixes

* **agent:** survive sidecar restarts + trim research_url context bloat ([#184](https://github.com/tmac1973/haruspex/issues/184)) ([a89da35](https://github.com/tmac1973/haruspex/commit/a89da35f79c4ea534fd5055b5da7162862af44c6))
* **inference:** save remote server URLs to the list without requiring Add ([#183](https://github.com/tmac1973/haruspex/issues/183)) ([bc279e8](https://github.com/tmac1973/haruspex/commit/bc279e8e6014de2a8e4d36973b0e0c57478b4920))

## [0.1.55](https://github.com/tmac1973/haruspex/compare/v0.1.54...v0.1.55) (2026-07-15)


### Features

* **inference:** predictive VRAM context cap + allow-spill toggle ([#181](https://github.com/tmac1973/haruspex/issues/181)) ([d371857](https://github.com/tmac1973/haruspex/commit/d371857b5dbe6793d6979320ad9f12659097c5c0))
* job-step timers, 256K context option, settings card order fix ([#180](https://github.com/tmac1973/haruspex/issues/180)) ([59ff503](https://github.com/tmac1973/haruspex/commit/59ff50352cd61c5d78f9275a9e3d9280864818d9))
* **jobs:** autonomous_coding job type — unattended ralph loop over a plan directory ([#175](https://github.com/tmac1973/haruspex/issues/175)) ([4cfa4eb](https://github.com/tmac1973/haruspex/commit/4cfa4eb284d5aef08ca2bdc9c0810dba87066c5c))
* **jobs:** convert job types to a plugin registry with a type_config column ([#174](https://github.com/tmac1973/haruspex/issues/174)) ([8c1f02c](https://github.com/tmac1973/haruspex/commit/8c1f02c1b70b84c91341ffe1ffcc27a4dd7e63a7))
* review remediation 2026-07 — responsiveness, UX recovery, a11y, provider descriptor ([#178](https://github.com/tmac1973/haruspex/issues/178)) ([f5f6888](https://github.com/tmac1973/haruspex/commit/f5f68888a72fc1f0d4bf9fd3fedbd4edf06e6ac8))
* **ui:** warm-neutral + teal UI refresh (design handoff implementation) ([#179](https://github.com/tmac1973/haruspex/issues/179)) ([ae744e4](https://github.com/tmac1973/haruspex/commit/ae744e493a45d7d1f8850bc9cd4c961a83f7c637))


### Bug Fixes

* **proxy:** reddit-aware fetch fallback — old.reddit first, dead .json rewritten ([#177](https://github.com/tmac1973/haruspex/issues/177)) ([51d78b9](https://github.com/tmac1973/haruspex/commit/51d78b9a84da51198316fedece78644d0d61ee22))
* **shell:** stop the assistant sidebar from freezing on long Code-mode sessions ([#176](https://github.com/tmac1973/haruspex/issues/176)) ([e73e179](https://github.com/tmac1973/haruspex/commit/e73e179431794cb1aedffd1442b829d111ae45e5))

## [0.1.54](https://github.com/tmac1973/haruspex/compare/v0.1.53...v0.1.54) (2026-07-09)


### Bug Fixes

* **inference:** stop leaking Qwen sampling params and template kwargs to non-Qwen remote models ([#172](https://github.com/tmac1973/haruspex/issues/172)) ([2c77bfe](https://github.com/tmac1973/haruspex/commit/2c77bfe7ef32b9e99835ae8144166cab1e2371ba))

## [0.1.53](https://github.com/tmac1973/haruspex/compare/v0.1.52...v0.1.53) (2026-07-09)


### Features

* **inference:** add OpenRouter as a first-class cloud backend ([#168](https://github.com/tmac1973/haruspex/issues/168)) ([6d8c566](https://github.com/tmac1973/haruspex/commit/6d8c5667c687bb498f1cf6285bb2f8f0fe89ce75))
* **jobs:** single model-source selector + shared ModeSelector radio cards ([#170](https://github.com/tmac1973/haruspex/issues/170)) ([84c541d](https://github.com/tmac1973/haruspex/commit/84c541de3462e6fbeffdd3cf84a3a907e143d98d))


### Code Refactoring

* dedup sweep — close out the 2026-07-08 duplication audit ([#169](https://github.com/tmac1973/haruspex/issues/169)) ([88190ad](https://github.com/tmac1973/haruspex/commit/88190ad7ba6d1caa3f51ccd86799ab4ade5b5338))

## [0.1.52](https://github.com/tmac1973/haruspex/compare/v0.1.51...v0.1.52) (2026-07-03)


### Features

* guided planning job type + reusable ask_user_question primitive ([#162](https://github.com/tmac1973/haruspex/issues/162)) ([b11c58c](https://github.com/tmac1973/haruspex/commit/b11c58ce4c088aa94e0cebbbc35cc975a5396a22))
* **inference:** scope the admission queue per provider lane ([#163](https://github.com/tmac1973/haruspex/issues/163)) ([8eccdc6](https://github.com/tmac1973/haruspex/commit/8eccdc6b6d71f8936f9421383ade765909896d9b))


### Bug Fixes

* **agent:** don't count blocked web reads against the turn budget ([#166](https://github.com/tmac1973/haruspex/issues/166)) ([872956f](https://github.com/tmac1973/haruspex/commit/872956fa34ab47f6b14f9942b3d5e36f16b27193))
* **guided-planning:** escape hatch, write verification, complete plans ([#165](https://github.com/tmac1973/haruspex/issues/165)) ([cf16373](https://github.com/tmac1973/haruspex/commit/cf1637347ea75f901dd7a27fd2627ebc8772eb25))
* **sandbox:** enforce sandbox switch at execution + recover stuck inference ([#160](https://github.com/tmac1973/haruspex/issues/160)) ([06a5ad6](https://github.com/tmac1973/haruspex/commit/06a5ad6a6480652a66d2db409f171fd4898992e3))
* **shell:** attach in-flight session scrollback to assistant context ([#161](https://github.com/tmac1973/haruspex/issues/161)) ([6c80c35](https://github.com/tmac1973/haruspex/commit/6c80c356b431b0565f31f5eb2c1ced6544807d0b))


### Documentation

* **readme:** correct shell execution claim; document Code mode + job types ([#164](https://github.com/tmac1973/haruspex/issues/164)) ([c940b35](https://github.com/tmac1973/haruspex/commit/c940b353dcd94a41432deaed49fc94b017b9aae7))

## [0.1.51](https://github.com/tmac1973/haruspex/compare/v0.1.50...v0.1.51) (2026-06-26)


### Features

* **agent:** show why a turn stopped (turn limit vs gave up) with a Continue action ([#147](https://github.com/tmac1973/haruspex/issues/147)) ([479fb90](https://github.com/tmac1973/haruspex/commit/479fb9061092777ed3fa4d179b47ab13ccaa599f))
* **code:** add exclude/count/files-only/context to code_grep ([5cbcd07](https://github.com/tmac1973/haruspex/commit/5cbcd07a4ce06c2c15fd30e2e60525d06a559952))
* **inference:** consume llama-toolchest capability discovery ([#130](https://github.com/tmac1973/haruspex/issues/130)) ([9400c22](https://github.com/tmac1973/haruspex/commit/9400c22b5b895e46dfb30cd1047dbea8e06d3553))
* **inference:** support multiple remote server URLs ([#129](https://github.com/tmac1973/haruspex/issues/129)) ([bef06be](https://github.com/tmac1973/haruspex/commit/bef06be59cdb946c7ec7a98ffee9c7c66bc3178b))
* **jobs:** audit mode, prompt catalog, and per-job remote model overrides ([3481253](https://github.com/tmac1973/haruspex/commit/3481253ba29b4a823ad0a502927574eea4080aca))
* **models:** Unsloth-only lineup, legacy migration, VRAM-aware context, correct sampling ([#142](https://github.com/tmac1973/haruspex/issues/142)) ([d005549](https://github.com/tmac1973/haruspex/commit/d005549ea62323e95e93fda578dbc4c0142244e8))
* **search:** add Startpage + Yahoo (Google/Bing-sourced) to the no-browser rotation ([#151](https://github.com/tmac1973/haruspex/issues/151)) ([15119d8](https://github.com/tmac1973/haruspex/commit/15119d8fd8dbcf4866d6d73ddd3f6e62f4942720))
* Shell-assistant Code mode — coding agent in the live terminal ([#132](https://github.com/tmac1973/haruspex/issues/132)) ([bb7eef6](https://github.com/tmac1973/haruspex/commit/bb7eef627e8f5ae2f781a1e4c1e1367568719f86))
* **shell:** in-distro WSL context capture (17d-2) ([7d4f261](https://github.com/tmac1973/haruspex/commit/7d4f261d3b41108173d09d4d371fd1e515b07005))
* **shell:** interactive terminal control tools (input, read, interrupt) ([#143](https://github.com/tmac1973/haruspex/issues/143)) ([c02eccc](https://github.com/tmac1973/haruspex/commit/c02ecccf6315e6d423b3aedbe005ab2af97c130d))
* **shell:** open the Shell tab on Windows (17e) ([bcd01d8](https://github.com/tmac1973/haruspex/commit/bcd01d801acb163d0080e07372886b8641316ef9))
* **shell:** PowerShell OSC 133 injection (17c capture) ([b36063f](https://github.com/tmac1973/haruspex/commit/b36063ffac9338e9c8cf60c71f8cd9c349deaf11))
* **shell:** PowerShell variant of the Code-mode prompt (17c-3) ([f63a8b4](https://github.com/tmac1973/haruspex/commit/f63a8b4bfe5b03b6329d30b02a82d003c3dea720))
* **shell:** PowerShell/Windows risk patterns ([d2d73c3](https://github.com/tmac1973/haruspex/commit/d2d73c31d60e2a072dbf67685f311298a2ea17f1))
* **shell:** route spawn through ShellSelection (17b spawn rewiring) ([08b24bb](https://github.com/tmac1973/haruspex/commit/08b24bb63caa5d0856681d22e281078f04498388))
* **shell:** run_command background/watch options + 30s default timeout ([#149](https://github.com/tmac1973/haruspex/issues/149)) ([6a10614](https://github.com/tmac1973/haruspex/commit/6a106146096d64e5e895a9bbac5ca42375db80bc))
* **shell:** Run/Paste cards for PowerShell suggestions ([a187ae6](https://github.com/tmac1973/haruspex/commit/a187ae6bf3dec6527e86704454d1f81e6ef80ebd))
* **shell:** shell catalog + selection model (17b backend) ([2da2536](https://github.com/tmac1973/haruspex/commit/2da2536614b6d1d82c01b0a7d0ca92b1bbd72f30))
* **shell:** shell picker UI (completes 17b) ([fbd24bb](https://github.com/tmac1973/haruspex/commit/fbd24bb2ba188e2e5ea480a68aa8b80994619a43))
* **shell:** Windows PTY baseline behind a dev flag (17a) ([a9cd117](https://github.com/tmac1973/haruspex/commit/a9cd1174a2b88725ea52b2c16b83292459b6a328))
* **shell:** Windows session context for the badge (17c-2) ([c6831bc](https://github.com/tmac1973/haruspex/commit/c6831bc4aae2484753317736e6a023c28e3263b7))
* **shell:** WSL OSC 133 injection (17d-1) ([df00cbc](https://github.com/tmac1973/haruspex/commit/df00cbc84a88e37f24555c4ebdb7a29cc0f3024a))
* **vision:** terminal snapshot tool + drag-drop/paste image attachments ([#144](https://github.com/tmac1973/haruspex/issues/144)) ([29ff67b](https://github.com/tmac1973/haruspex/commit/29ff67b8d6b7db6cd7cc5e2ca00e84ba67aed117))


### Bug Fixes

* **build:** exclude src-tauri from the Vite dev watcher (Windows EBUSY) ([868a7fa](https://github.com/tmac1973/haruspex/commit/868a7fae6c2c0833ddb1cd9c7ac0e321d2b69d70))
* **chat:** attach dropped images via Tauri's native drag-drop event ([#146](https://github.com/tmac1973/haruspex/issues/146)) ([4d475a2](https://github.com/tmac1973/haruspex/commit/4d475a25a396fc98db317ece013557c18cf0cfc6))
* **chat:** stop a stray image drop from navigating the webview (app hang) ([#145](https://github.com/tmac1973/haruspex/issues/145)) ([49161d0](https://github.com/tmac1973/haruspex/commit/49161d02f65bd9244839e5aa9224c2fc4c1816d6))
* **fs-tools:** reject '..' traversal lexically so it holds on Windows ([7521030](https://github.com/tmac1973/haruspex/commit/75210305087041464d7cd0f9bb3b292f9f5855c4))
* **hardware:** detect NVIDIA VRAM and avoid iGPU shadowing ([362b30f](https://github.com/tmac1973/haruspex/commit/362b30f6569bb7a3df695e28dd17e3e31c0cc7b0))
* **refactor:** address code-review findings on the dedup branch ([673c311](https://github.com/tmac1973/haruspex/commit/673c3115fb6541d843466c03836332b0021ea892))
* **scripts:** dev-setup.sh delegates sidecar build to build-sidecars.sh ([631f0ff](https://github.com/tmac1973/haruspex/commit/631f0ffcef89a52525969ad03ed1c1604f116a50))
* **scripts:** don't let rustup's stderr abort windows-setup.ps1 ([8d5b42d](https://github.com/tmac1973/haruspex/commit/8d5b42d26c76ee39220058ce704dfb84d7b9bee3))
* **scripts:** install LLVM/libclang in windows-setup.ps1 for koko build ([0fa4db9](https://github.com/tmac1973/haruspex/commit/0fa4db92c68d19d55cc9ed32c2467f232ffa9deb))
* **scripts:** make Pyodide wheel resolver work on Windows ([4f5e9ad](https://github.com/tmac1973/haruspex/commit/4f5e9ada197de6b4d88abd00724ac1d3fbe376d4))
* **scripts:** make windows-setup.ps1 pure ASCII ([05169f0](https://github.com/tmac1973/haruspex/commit/05169f02496a8a275c578418cd7d775121467dd5))
* **search:** stop the auto-rotation rate-limit death spiral ([#150](https://github.com/tmac1973/haruspex/issues/150)) ([2c29de7](https://github.com/tmac1973/haruspex/commit/2c29de7961e89da3c5eba490a8872d510672fd4d))
* **shell:** dispose xterm input listeners on restart (keystroke duplication) ([00afccb](https://github.com/tmac1973/haruspex/commit/00afccb6dbe7629a34cad64c105ff122ed5ce91d))
* **shell:** launch PowerShell with -ExecutionPolicy Bypass for the hook ([811c887](https://github.com/tmac1973/haruspex/commit/811c887da896085763f047f80d677dfc4d47d927))
* **shell:** map WSL /mnt paths to Windows for the fs tools ([56c8815](https://github.com/tmac1973/haruspex/commit/56c8815e531be1d84d688aa59e9356c4ba4e4175))
* **shell:** normalize Windows cwd from OSC 7 ('/C:/...' -&gt; 'C:\\...') ([2f2f710](https://github.com/tmac1973/haruspex/commit/2f2f710c5a8de895ae540f4dd2273a96eaaec529))
* **shell:** reset command session-approval on New Chat ([47da02a](https://github.com/tmac1973/haruspex/commit/47da02af98d0988fa5428dca8745873a1f237c4e))
* **shell:** resolve shell-integration dir from source first in dev ([c641375](https://github.com/tmac1973/haruspex/commit/c641375b0e0b73d333e3d1d575522a78ef3f4f1c))
* **shell:** retain tool-call history across Code-mode turns ([f2f1309](https://github.com/tmac1973/haruspex/commit/f2f13092b2221281e3987012f7a0927c8ae4837d))
* **shell:** route one-shot run_command through the session shell (17d-3) ([395b24d](https://github.com/tmac1973/haruspex/commit/395b24d604911deaa2169c94f00c19119b3c7ff1))
* **shell:** run clipboard reads off the main thread ([#128](https://github.com/tmac1973/haruspex/issues/128)) ([77f61e1](https://github.com/tmac1973/haruspex/commit/77f61e1b35c05c33b42662a3de69ad6496131d03))
* **shell:** tolerate CRLF in the WSL-sourced hook + force LF via gitattributes ([581d583](https://github.com/tmac1973/haruspex/commit/581d58304144b2ae760329f1b0663a27db5a5e11))


### Code Refactoring

* **agent:** dedup spill/overflow, sampling spread, recovery nudges ([c5e0ed7](https://github.com/tmac1973/haruspex/commit/c5e0ed728eb30202ec85f5f7fa149d3289232a95))
* **fs_tools,code:** share dir-listing and file-walk loops ([0da5d3d](https://github.com/tmac1973/haruspex/commit/0da5d3d1cb4c3060c1dda4f05737a2eec6e43637))
* **fs_tools,db:** dedup ODF manifest prologue + JobSummary query ([f208ee7](https://github.com/tmac1973/haruspex/commit/f208ee733ec129125c1a19deba0c473bfe0636f9))
* **fs_tools:** dedup the document writers ([e3123e8](https://github.com/tmac1973/haruspex/commit/e3123e855f5074ddbe5311a5340ae13636d53d6e))
* **fs_tools:** wrap_to_width delegates to wrap_styled_words ([016971e](https://github.com/tmac1973/haruspex/commit/016971e175453b409cafbac5ef9546f4928afe15))
* **inference:** share probe types + model-pick precedence ([df7e8a1](https://github.com/tmac1973/haruspex/commit/df7e8a131abbc8fa69c591d81e1851c60cace103))
* **jobs:** extract runJobTurn for the per-job inference-slot turn ([b84736c](https://github.com/tmac1973/haruspex/commit/b84736c10f21c30618cf665945a0351ef1d8b74d))
* **models:** extract shared download_to_partial helper ([865dcb0](https://github.com/tmac1973/haruspex/commit/865dcb09889728ca7e74722bf3bab43666f66397))
* **models:** share model-download progress listener lifecycle ([358567f](https://github.com/tmac1973/haruspex/commit/358567f5e9d196efdbd5959906099ff88f1f508c))
* **proxy/search:** extract shared scrape_engine helper ([ec05995](https://github.com/tmac1973/haruspex/commit/ec059957e226573fc0eca28ba407bd3b863c50a2))
* **proxy:** share fetch-client builder + non-2xx status mapper ([7dac3d5](https://github.com/tmac1973/haruspex/commit/7dac3d592649d09eec8a2399649ed1f293ff57ea))
* **sandbox:** dedup worker respond, byte coercion, run guards ([111a7e6](https://github.com/tmac1973/haruspex/commit/111a7e64b767b64ee0cda9ce550d12c17e66c83d))
* **shell,email:** share session spawn + text truncation/collapse ([9065126](https://github.com/tmac1973/haruspex/commit/90651268d4649545c165139e15dae19a92a585a3))
* **stores:** centralize db_* IPC wrappers behind dbCall ([d519c4c](https://github.com/tmac1973/haruspex/commit/d519c4c30cc2c7558e31e3d2f1e056ee8d807fee))
* **ui:** share stats-row builder + clickable-row a11y action ([c9d1175](https://github.com/tmac1973/haruspex/commit/c9d1175a029528f0a9f954e6b9f9c58033f05cb4))


### Documentation

* **audits:** code duplication audit (2026-06-25) ([473ea7c](https://github.com/tmac1973/haruspex/commit/473ea7c48c9cbc403c28034d4af8d74267989baa))
* **plan:** account for Code mode in the phase-17 Windows plan ([2062df9](https://github.com/tmac1973/haruspex/commit/2062df9475090cd374a90244117766f5d82c9dd2))
* **readme:** per-platform all-in-one dev setup commands ([#154](https://github.com/tmac1973/haruspex/issues/154)) ([94d4f35](https://github.com/tmac1973/haruspex/commit/94d4f35ce98f960604c4d8d5162f81689b0a24cc))

## [0.1.50](https://github.com/tmac1973/haruspex/compare/v0.1.49...v0.1.50) (2026-06-17)


### Bug Fixes

* **agent:** re-stream when post-tools reply is thinking-only ([#126](https://github.com/tmac1973/haruspex/issues/126)) ([f40aadc](https://github.com/tmac1973/haruspex/commit/f40aadcd9e35fed08a478f7fcc1a1ccc57ed8315))
* **sandbox:** make inline chart/figure display reliable ([#124](https://github.com/tmac1973/haruspex/issues/124)) ([1b105c6](https://github.com/tmac1973/haruspex/commit/1b105c6780bc7ee8ec37f72f3c414918d8188444))
* **shell:** make paste reliable and add middle-click primary paste ([#125](https://github.com/tmac1973/haruspex/issues/125)) ([731ba4f](https://github.com/tmac1973/haruspex/commit/731ba4fd25d1edb595f30e5bde4f380162bb14b4))

## [0.1.49](https://github.com/tmac1973/haruspex/compare/v0.1.48...v0.1.49) (2026-06-15)


### Bug Fixes

* **build:** ship a working Vulkan backend in Linux releases ([#122](https://github.com/tmac1973/haruspex/issues/122)) ([faae5e1](https://github.com/tmac1973/haruspex/commit/faae5e18e3b601b7b08d8f99837ed0f15045d240))

## [0.1.48](https://github.com/tmac1973/haruspex/compare/v0.1.47...v0.1.48) (2026-06-14)


### Bug Fixes

* **ci:** strip CRLF from Windows pyodide wheel resolver ([#120](https://github.com/tmac1973/haruspex/issues/120)) ([a05d73f](https://github.com/tmac1973/haruspex/commit/a05d73f2ff2a6acba1b05e212d324d2f25c45610))

## [0.1.47](https://github.com/tmac1973/haruspex/compare/v0.1.46...v0.1.47) (2026-06-14)


### Features

* **sandbox:** bundle plotly.js so plotly renders with zero network ([79068ca](https://github.com/tmac1973/haruspex/commit/79068ca0a9f7dda87180e0dea6a70a6b1d7777df))
* **sandbox:** bundle Pyodide stack locally + split install/exec timeout ([8516e21](https://github.com/tmac1973/haruspex/commit/8516e2158f6b90423b45a03cd026c1e7dd732c5b))
* **sandbox:** bundle Pyodide stack locally + split install/exec timeout ([6badfd2](https://github.com/tmac1973/haruspex/commit/6badfd20110a8d66f119b0955531c39c9454ae0f))
* **sandbox:** bundle requests + plotly for offline use ([e3a104b](https://github.com/tmac1973/haruspex/commit/e3a104bd09449d3ab8f687df3889ad04ccd5cba6))
* **server:** capture llama-server crash telemetry ([2205bed](https://github.com/tmac1973/haruspex/commit/2205bedb94922415b0d78768811a8c388678b676))
* **server:** capture llama-server crash telemetry ([f2be88b](https://github.com/tmac1973/haruspex/commit/f2be88be29d31a1247ae74129605dab71008f8b5))
* **shell:** show tokens/second on shell assistant messages ([f28c2fe](https://github.com/tmac1973/haruspex/commit/f28c2fe18275690321ad73ffacae138fb8c11ac5))
* **shell:** show tokens/second on shell assistant messages ([812ac32](https://github.com/tmac1973/haruspex/commit/812ac320b490ad7d0484861b572ccdaa5d47f169))
* **tools:** honest failure icons + absorb avoidable first-try failures ([3b62ab2](https://github.com/tmac1973/haruspex/commit/3b62ab2912ecef98a2f4e98e5c85b205f032aa00))
* **tools:** honest failure icons + absorb avoidable first-try tool failures ([81acebd](https://github.com/tmac1973/haruspex/commit/81acebd1e6d5922f55626e608afb2bf9850f261e))


### Bug Fixes

* **backend:** transactional replace_messages, non-blocking rate limit ([e2f7115](https://github.com/tmac1973/haruspex/commit/e2f71151f6f6412c6d397a82df8bf8d28fe50019))
* **build:** silence ts-rs serde-attr parse warnings ([933b22f](https://github.com/tmac1973/haruspex/commit/933b22faa1c299d7fb3c4198dc78560068b46a66))
* **chat:** remap per-message artifacts on compaction and persist them ([521b475](https://github.com/tmac1973/haruspex/commit/521b475a1c52deec5b5ed28c4638d012d786aed8))
* correctness batch — IMAP injection, download integrity, docx extraction, compaction artifacts ([bbd2333](https://github.com/tmac1973/haruspex/commit/bbd23331a9f114a8d7d5efedd1389e6d4196e8ae))
* **email:** sanitize IMAP SEARCH filter values against CRLF injection ([21ed7f8](https://github.com/tmac1973/haruspex/commit/21ed7f82bcd145a445b7f26058d592868cff4c27))
* **fs:** docx tag-boundary scanning, entity decoding, xlsx NaN cells ([6cc4f59](https://github.com/tmac1973/haruspex/commit/6cc4f59331221cba099c36a708290e70f92c092e))
* **models:** verify downloads and restart resume when Range is ignored ([5f1fb6e](https://github.com/tmac1973/haruspex/commit/5f1fb6e858d8a5a7df2046c0c34f4e7ede274d12))
* **parser:** guard structured tool-call JSON parsing ([6b4e4c7](https://github.com/tmac1973/haruspex/commit/6b4e4c7858d528d59f4474ee13e190781d91e137))
* **proxy:** truncate fetched page text on a char boundary ([04c86ef](https://github.com/tmac1973/haruspex/commit/04c86ef98c4f059fa0e59d194bb966f3a905f2ba))
* **proxy:** truncate fetched page text on a char boundary ([f544809](https://github.com/tmac1973/haruspex/commit/f544809f042ab8e0bc25c15b35ac856ff7e72ccf))
* **sandbox:** label bundled-wheel installs honestly ([1ba00c4](https://github.com/tmac1973/haruspex/commit/1ba00c492e682dfab527fd1c72694bfb19403c4c))
* **sandbox:** label bundled-wheel installs honestly ([8955492](https://github.com/tmac1973/haruspex/commit/89554920595c4e6d999dcf12e2ef6f682b785a2b))
* **sandbox:** make synchronous requests/urllib reach arbitrary URLs ([a7bfc9d](https://github.com/tmac1973/haruspex/commit/a7bfc9dd4cf403bab2afc623eae03d972b3d7ac3))
* **sandbox:** make synchronous requests/urllib reach arbitrary URLs ([ff0ec9b](https://github.com/tmac1973/haruspex/commit/ff0ec9b09d787dea4eade0db95032628584f634c))
* **sandbox:** start the exec timeout after boot, fix tool-doc default ([f917583](https://github.com/tmac1973/haruspex/commit/f917583c80c23afe76282020a8816bc2064f40f0))
* **sandbox:** stop run_python lint-failure loops ([326ea92](https://github.com/tmac1973/haruspex/commit/326ea92fd78caf2dd95874cff0161bd791b377ed))
* **sandbox:** stop run_python lint-failure loops ([8ed6b07](https://github.com/tmac1973/haruspex/commit/8ed6b0763c4db71cdb2f7ac78a8d595c247d95dd))
* **sandbox:** vendor pyodide-http wheel for offline boot ([405000c](https://github.com/tmac1973/haruspex/commit/405000c7decbf5e61e3cbc3174c7a928bea53801))
* **security:** re-validate redirect hops and close IPv6 SSRF gaps ([8748277](https://github.com/tmac1973/haruspex/commit/8748277d69b237f0b7da4e3a94ce5f093d23ef5f))
* **security:** sanitize LLM-derived HTML before render and set a CSP ([ed4d38d](https://github.com/tmac1973/haruspex/commit/ed4d38deb329738880ac5c8ec3c851cd25af10fb))
* **security:** truncate user-derived text on char boundaries ([929e8f8](https://github.com/tmac1973/haruspex/commit/929e8f8584d989478cf07ef92395b7e46f0644ef))
* **security:** XSS sanitization + CSP, SSRF redirect validation, char-boundary panics ([0de44a3](https://github.com/tmac1973/haruspex/commit/0de44a3d7c7436a7eae8bbcc788b9453f6947919))
* **shell:** correct garbled fish capture on the Shell tab ([d0aa9f9](https://github.com/tmac1973/haruspex/commit/d0aa9f9db74fe239bf41012bf7fd040008e7630a))
* **shell:** correct garbled fish capture on the Shell tab ([a44d039](https://github.com/tmac1973/haruspex/commit/a44d03996bfc632f5f380b2afd989186ed82d4dd))
* **shell:** resolve relative fs_* paths against the shell cwd ([f04e838](https://github.com/tmac1973/haruspex/commit/f04e838743e9f1c687cbbad4887afe19c8eec5fc))
* **shell:** resolve relative fs_* paths against the shell cwd ([1f5f198](https://github.com/tmac1973/haruspex/commit/1f5f1987d2eb271f47c2576d21796fdaf024f31e))
* silence two benign console/build warnings ([aeb6aa0](https://github.com/tmac1973/haruspex/commit/aeb6aa073e657f5099711345e39a5aa11c4b6373))


### Code Refactoring

* **agent:** shared turn core + step helpers (audit step 4) ([3073d6a](https://github.com/tmac1973/haruspex/commit/3073d6a4bede61b657561304bb0dd5aabe3e8b19))
* **agent:** shared turn core + step helpers (audit step 4) ([d758b94](https://github.com/tmac1973/haruspex/commit/d758b9490cede8a614235b300142adbcd098d1be))
* **api,layout:** cut chatCompletion + onGlobalKeydown complexity ([55559d5](https://github.com/tmac1973/haruspex/commit/55559d599cb3b6763440235f0f7e50e3486efa60))
* **chat:** extract replaySandboxCall to flatten restore loop ([3cd1bcd](https://github.com/tmac1973/haruspex/commit/3cd1bcd4abebc7051a0bf5a3e3840fdb60928eec))
* **chat:** extract sendMessage callback bundle and finalizer ([d66ac93](https://github.com/tmac1973/haruspex/commit/d66ac937fe72605cc8f470536219c40d6fbfe3bd))
* **complexity:** decompose spawn_output_reader and runIteration ([78e39a7](https://github.com/tmac1973/haruspex/commit/78e39a7508f90a80216705f34b7a37f1962f61f1))
* **config:** single-source ctx-size + searxng/voice defaults (X4/X5) ([ebc5590](https://github.com/tmac1973/haruspex/commit/ebc5590ca2d82c6184bfeb3a20633c689a40c32a))
* **config:** single-source ctx-size + searxng/voice defaults (X4/X5) ([a5f333a](https://github.com/tmac1973/haruspex/commit/a5f333af0b2feabb8fe34fefeb6006beeb77ae23))
* **db:** recover poisoned locks and move inline SQL into repository ([1bceb67](https://github.com/tmac1973/haruspex/commit/1bceb6718240919727d9f0bf9212fb082b02858d))
* **db:** simplify update_engine_stat failure-column mapping ([dddd0fc](https://github.com/tmac1973/haruspex/commit/dddd0fcec277f26a7ade2243d958a95614b2d70e))
* **db:** split monolithic db.rs into domain modules ([c435f08](https://github.com/tmac1973/haruspex/commit/c435f0888147d0e6077ce4972de4105a6d91982f))
* **dedupe:** extract pure-utility helpers (audit roadmap step 1) ([b5d2b83](https://github.com/tmac1973/haruspex/commit/b5d2b83a91e4d454cef3f049934af49070ba8a7a))
* **dedupe:** pure-utility helpers (audit roadmap step 1) ([0552a47](https://github.com/tmac1973/haruspex/commit/0552a4708d649436c979ac297f8096ba5e13b68c))
* **F10:** extract python.worker message dispatch + test harness ([da28a01](https://github.com/tmac1973/haruspex/commit/da28a0196dac5c4c2444ba1f7b0541bd49930224))
* **F10:** worker-manager onMessage dispatch table + tests ([3e6f097](https://github.com/tmac1973/haruspex/commit/3e6f097f68a1a200db7f264dfe4d0b1ae0deffd8))
* **F12:** extract + test search_auto engine ordering ([a220af5](https://github.com/tmac1973/haruspex/commit/a220af5a1837567345d4fa536223adb7ce74c154))
* **F15:** simplify coerce/diagnose/stepLabel + add tests ([879feb9](https://github.com/tmac1973/haruspex/commit/879feb973faf131455ad0c7fb28807e2b0a03948))
* **F9:** extract + test download_file resume/speed math ([3fc4331](https://github.com/tmac1973/haruspex/commit/3fc433115bf9be6dcf583ab609ec93e03b3b7cf5))
* finish complexity audit — deferred items + warning sweep ([0dde89a](https://github.com/tmac1973/haruspex/commit/0dde89ab888a0b29c6e4afa793160189c294cbe8))
* **fs_tools:** dedupe build_pdf page-break + font-set logic ([7b4ed85](https://github.com/tmac1973/haruspex/commit/7b4ed8535209f4dee6df3a2f722cf16846142dc7))
* **fs_tools:** extract paragraph emit helpers in docx + odt ([a28b658](https://github.com/tmac1973/haruspex/commit/a28b658bb74374a976709beb3eb5d8408589bf54))
* **fs_tools:** share ODF + OOXML scaffolding + image-index (step 3b) ([9ca5fda](https://github.com/tmac1973/haruspex/commit/9ca5fda78ad18fd52feb4f116f663160a0d8effa))
* **fs_tools:** share ODF + OOXML scaffolding + image-index (step 3b) ([00f5e77](https://github.com/tmac1973/haruspex/commit/00f5e777e1e8f819c43946faa2dd09caab34274d))
* **fs_tools:** share write-tail/size-caps/sizing/test helpers (step 3a) ([bd6bf8d](https://github.com/tmac1973/haruspex/commit/bd6bf8d049c156262ec5a96a212bdec9e2f0c4ba))
* **fs_tools:** share write-tail/size-caps/sizing/test helpers (step 3a) ([84c4c37](https://github.com/tmac1973/haruspex/commit/84c4c37b70197b465d9c317122821ae52d2be915))
* **ipc:** generate boundary TS types from Rust via ts-rs ([85149a6](https://github.com/tmac1973/haruspex/commit/85149a63ea160bb57504b7cade21091b08f4a1c1))
* **ipc:** single-source ports + dedupe fetch-timeout (step 6) ([436c4bf](https://github.com/tmac1973/haruspex/commit/436c4bfd551666356cf83994eeaba1dd27e293d9))
* **ipc:** single-source ports + dedupe fetch-timeout (step 6) ([88f3acf](https://github.com/tmac1973/haruspex/commit/88f3acf6aeb2d83ef38fc1cbf46250ac73e1d5eb))
* **ipc:** typed Rust→TS bindings (ts-rs) + command-name drift guard ([94c70fe](https://github.com/tmac1973/haruspex/commit/94c70fea77da8de1f2e189765681cdf21bc2c22b))
* **iteration:** clear residual complexity warnings ([496b62b](https://github.com/tmac1973/haruspex/commit/496b62b613636ddac5fe67bbbebafe8e025f0081))
* **jobs:** shared JobStepCard + global status-pill (C1/C5) ([2c48fa9](https://github.com/tmac1973/haruspex/commit/2c48fa9364a49263757aa9fee9d9b11f81675d13))
* **jobs:** shared JobStepCard + global status-pill (C1/C5) ([02604f3](https://github.com/tmac1973/haruspex/commit/02604f36c9ac9a941c15bbca7e39a73fd4ff59af))
* **modals:** migrate Help + Startup onto shared Modal (C6) ([61af260](https://github.com/tmac1973/haruspex/commit/61af260c2ce02f82bbd51fee14ef3ee08a9d62a4))
* **modals:** migrate Help + Startup onto shared Modal (C6) ([3dc234e](https://github.com/tmac1973/haruspex/commit/3dc234ee47450ab6697e5640a7ec63c86afec5ba))
* **models:** extract hardware detection into hardware.rs (A2) ([ea3bdfe](https://github.com/tmac1973/haruspex/commit/ea3bdfef43670407b9078682ce854e49f452674c))
* **models:** table-driven hardware recommendation thresholds ([472cd11](https://github.com/tmac1973/haruspex/commit/472cd11202c2c00625c4ed549991aad0afaff4d6))
* **proxy:** split god module, invert db dependency, dedupe engine plumbing ([db7fe78](https://github.com/tmac1973/haruspex/commit/db7fe78c89ef0ffc790142f1d09aa8527895cb98))
* **proxy:** split god module, invert db dependency, dedupe engines ([205c327](https://github.com/tmac1973/haruspex/commit/205c327800d28024dedf22afcdb027108b5c5245))
* remediate code-complexity audit (god-functions, db split, doc-builder DRY) ([0e0b947](https://github.com/tmac1973/haruspex/commit/0e0b947652cd6d85af5c5386b296f54976babb8c))
* **rust:** sidecar spawn/reader + fs read-guard dedup (loose ends) ([2652edb](https://github.com/tmac1973/haruspex/commit/2652edb0657fc0556dfd76fca9a7eb03fcb582dd))
* **rust:** sidecar spawn/reader + fs read-guard dedup (loose ends) ([0685b33](https://github.com/tmac1973/haruspex/commit/0685b336407483bc843f73d2547a3994b642d60c))
* **sandbox:** decompose python worker init into boot phases ([5d995c4](https://github.com/tmac1973/haruspex/commit/5d995c46062be204dbf0550aaa42e4093b806de8))
* **settings:** shared .settings-section scaffolding (C2) ([2e1aed3](https://github.com/tmac1973/haruspex/commit/2e1aed3d75950c5a3d6ef97f62e1a5505cdfa3d4))
* **settings:** shared .settings-section scaffolding (C2) ([9c1539f](https://github.com/tmac1973/haruspex/commit/9c1539fbfb5a2abc0bd471b37f41d809c54f76da))
* **setup:** decompose runTestQuery streaming + polling tangle ([23a7817](https://github.com/tmac1973/haruspex/commit/23a781706d84875378a112f8e5f8ca2b7a5fc0c2))
* **shell:** dedupe command-line resolution (B/C markers) ([59b4972](https://github.com/tmac1973/haruspex/commit/59b497217abc84736b8fa0c8a74d136bccabe116))
* **sidecar:** centralize loopback host + health-poll timeouts (A4) ([c7ad858](https://github.com/tmac1973/haruspex/commit/c7ad858874255c70044c81de4b01d3a2c85b5253))
* **sidecars:** share library-path/URL/kill/health helpers (step 2) ([346c4d5](https://github.com/tmac1973/haruspex/commit/346c4d509d910d3049402d29941e025ad2748426))
* **sidecars:** share library-path/URL/kill/health helpers (step 2) ([ae3a9f4](https://github.com/tmac1973/haruspex/commit/ae3a9f480532a006b8ee0831652f562f17bd4838))
* **stores:** break chat&lt;-&gt;sandbox import cycle (A1) ([314f78c](https://github.com/tmac1973/haruspex/commit/314f78cd2026b1a3381651121ee2d5489561ce99))
* **ts:** finish errMessage + copy-action adoption (loose ends) ([df77d04](https://github.com/tmac1973/haruspex/commit/df77d048462eec37a112f2536f509f9c274f15c1))
* **ts:** finish errMessage + copy-action adoption (loose ends) ([68b9af1](https://github.com/tmac1973/haruspex/commit/68b9af19270a4d2776a627e3ac693c6f3a378c42))
* **ui:** safe CSS/util dedup — success var, thin-scroll, duration, keyed copy (step 5a) ([52ec801](https://github.com/tmac1973/haruspex/commit/52ec801754e9e3eaab76a7c11ddce2e7745490db))
* **ui:** safe CSS/util dedup (step 5a) ([d634949](https://github.com/tmac1973/haruspex/commit/d634949f01422bfdf40f944428d7a74a7d55796c))


### Documentation

* **audit:** add architecture review ([f19ac5a](https://github.com/tmac1973/haruspex/commit/f19ac5a517c8ee86c60d731a65109df95a46038a))
* **audit:** add code complexity audit report ([f071ca8](https://github.com/tmac1973/haruspex/commit/f071ca8521fe35be0e02d3ed58949db83d9ea71c))
* **audit:** add code-duplication audit report ([732362c](https://github.com/tmac1973/haruspex/commit/732362c9e93c5ca8c0dbc3a7f29536f961c3f818))
* **audit:** add codebase review 2026-06-11 (bugs, coverage, remediation status) ([0961db8](https://github.com/tmac1973/haruspex/commit/0961db8ff0149be0bd171765b35ad65f25d24af7))
* **audit:** code-duplication audit report ([3d4d90a](https://github.com/tmac1973/haruspex/commit/3d4d90a88995c96366062a823af4d5454e58ea9d))
* **audit:** drop phantom poison-recovery follow-up ([3ba5572](https://github.com/tmac1973/haruspex/commit/3ba5572b6f5e33cee58cbc2f928694a30439821b))
* **audit:** proposal for typed Rust&lt;-&gt;TS IPC bindings (X2/X3) ([518a20d](https://github.com/tmac1973/haruspex/commit/518a20d219ca24ecf8a39e5cb40316418096de64))
* **audit:** record remediation status + outstanding items ([51b433d](https://github.com/tmac1973/haruspex/commit/51b433d09803541faecd2b38668e3e0c0bb97dea))
* **audit:** record remediation status + outstanding items ([4cbde22](https://github.com/tmac1973/haruspex/commit/4cbde22cf7b833aca1f5aa51d6cdcbe060a0b346))
* **audit:** typed Rust↔TS IPC bindings proposal (X2/X3) ([21c0f48](https://github.com/tmac1973/haruspex/commit/21c0f48b2c75ac598f05055d71b955a840616376))

## [0.1.46](https://github.com/tmac1973/haruspex/compare/v0.1.45...v0.1.46) (2026-06-08)


### Features

* **shell:** default Run auto-submit to off ([1eb72c0](https://github.com/tmac1973/haruspex/commit/1eb72c0ab2b6dc190651d17304d1d711380fd039))
* **shell:** per-command Run buttons + optional Run auto-submit ([9ac1d07](https://github.com/tmac1973/haruspex/commit/9ac1d0734d5b25d9d077dc68769d8dd4a290568a))
* **shell:** per-command Run buttons + optional Run auto-submit ([b6f13ec](https://github.com/tmac1973/haruspex/commit/b6f13ec0619191c2b0a7db6572856dd8a5ba6923))
* **shell:** submit recent commands to assistant (button + F4); Run auto-submit off by default ([de21a5a](https://github.com/tmac1973/haruspex/commit/de21a5ad5c297c775ba10b3b827468b58a42c720))
* **shell:** submit recent commands to assistant via button + F4 ([2da9c8c](https://github.com/tmac1973/haruspex/commit/2da9c8c660389a726e11066452a684d277ab1cc0))


### Bug Fixes

* **shell:** always set TERM=xterm-256color for PTY sessions ([837d47d](https://github.com/tmac1973/haruspex/commit/837d47ddd4b9ba6bd4707f63da423059e08853bd))
* **shell:** always set TERM=xterm-256color for PTY sessions ([e6b23bc](https://github.com/tmac1973/haruspex/commit/e6b23bcd899fbd4803a24d89b68c8b2f337c1b6f))

## [0.1.45](https://github.com/tmac1973/haruspex/compare/v0.1.44...v0.1.45) (2026-06-07)


### Features

* **shell:** detach shell tabs into their own windows ([c8b4e7d](https://github.com/tmac1973/haruspex/commit/c8b4e7d9f7fabedecdde017d36ef53aeb6722b87))
* **shell:** multiple shell tabs + detachable windows on a shared inference queue ([b1c1c62](https://github.com/tmac1973/haruspex/commit/b1c1c626b78c470f58e80a0a04d5c99282d61934))
* **shell:** multiple shell tabs in one window ([577eb71](https://github.com/tmac1973/haruspex/commit/577eb717b0eb335f7fc43370bd19235fc45c7eac))


### Bug Fixes

* **audio:** F2/F3 media hotkeys no-op in packaged builds ([6ed5445](https://github.com/tmac1973/haruspex/commit/6ed544536f6fed7201bd4daec2e23ff58603ea5d))
* **audio:** F2/F3 media hotkeys no-op in packaged builds ([1254d80](https://github.com/tmac1973/haruspex/commit/1254d800c85c03a7ef69f20a61b250e3cdffa933))
* **shell:** bias assistant toward web search over training data ([61d8625](https://github.com/tmac1973/haruspex/commit/61d862545277fe144f6d35594017f01cec895d54))
* **shell:** clean scrollback handoff + hotkeys in detached windows ([cfa663f](https://github.com/tmac1973/haruspex/commit/cfa663fa923d44474b6b026bf5053e93822bb4ba))
* **shell:** keep PTY alive when opening settings ([5e0a566](https://github.com/tmac1973/haruspex/commit/5e0a5666af3427374d37ee3eaf875bd57819eb22))
* **shell:** persist PTY across settings + search-first assistant prompt ([b401045](https://github.com/tmac1973/haruspex/commit/b4010455515d938c32b03fd8a7cd56334d81f737))
* **shell:** proportion detached window to terminal + sidebar ([a55566c](https://github.com/tmac1973/haruspex/commit/a55566ce1573bc43a4760f6510e6a2f4677893ff))
* **shell:** Run auto-submit on long-lived/detached sessions ([409046d](https://github.com/tmac1973/haruspex/commit/409046d1a516ceb6a8f1b4023ef15741170affdb))


### Code Refactoring

* **inference:** move the inference queue into Rust ([99449a1](https://github.com/tmac1973/haruspex/commit/99449a18436e7b57ed0f33340ca36c1503fc9ad8))

## [0.1.44](https://github.com/tmac1973/haruspex/compare/v0.1.43...v0.1.44) (2026-06-07)


### Bug Fixes

* **shell:** strip AppImage libs from spawned shell's LD_LIBRARY_PATH ([3b6738d](https://github.com/tmac1973/haruspex/commit/3b6738d8b2c822214df91a9e29a3e2945861b05d))
* **shell:** strip AppImage libs from spawned shell's LD_LIBRARY_PATH ([15cb6c3](https://github.com/tmac1973/haruspex/commit/15cb6c3d04d8a82025703b194cb035fee7e53e06))

## [0.1.43](https://github.com/tmac1973/haruspex/compare/v0.1.42...v0.1.43) (2026-06-06)


### Bug Fixes

* **jobs:** run buttons hidden by shell-button CSS class collision ([5966cf4](https://github.com/tmac1973/haruspex/commit/5966cf40edca3ce027d106e4869bcdc6d0771a58))
* **jobs:** run buttons hidden by shell-button CSS class collision ([d0e7319](https://github.com/tmac1973/haruspex/commit/d0e73199b454f480ee3066b9dd762a8b86a056e9))

## [0.1.42](https://github.com/tmac1973/haruspex/compare/v0.1.41...v0.1.42) (2026-06-06)


### Bug Fixes

* **shell:** warn on risky commands for Paste, not just Run ([68d4a27](https://github.com/tmac1973/haruspex/commit/68d4a278b23b0d464a2527e5ab7a0b3eb175b21e))
* **shell:** warn on risky commands for Paste, not just Run ([fe35a40](https://github.com/tmac1973/haruspex/commit/fe35a40548549186a6e2c72c0df2198aafefea02))

## [0.1.41](https://github.com/tmac1973/haruspex/compare/v0.1.40...v0.1.41) (2026-06-06)


### Features

* **agent:** guarantee requests fit context with a self-calibrating pre-send guard ([f6f675e](https://github.com/tmac1973/haruspex/commit/f6f675e6ba80820b9c3e7d1155c5a27238c3d391))
* **sandbox:** ruff pre-run lint pass + compress failed run_python steps ([024eeee](https://github.com/tmac1973/haruspex/commit/024eeee064014f33c751e39d94773761734e2ce1))
* **sandbox:** ruff pre-run lint pass + compress failed run_python steps ([1d4acf7](https://github.com/tmac1973/haruspex/commit/1d4acf7a18c0750768bada18f36ed40a6c3c13f0))
* **shell, audio:** mic input in shell + F1/F2/F3 global media hotkeys ([b00557f](https://github.com/tmac1973/haruspex/commit/b00557ff99dd89eec298f96a424e035a9fd16d33))
* **shell:** add Shell tab with PTY-backed terminal (15a) ([258b549](https://github.com/tmac1973/haruspex/commit/258b5491babfbcbe7fce18fbc1686fc90228ca72))
* **shell:** chat composer in the sidebar for follow-up questions ([5b244af](https://github.com/tmac1973/haruspex/commit/5b244afce95badd7dc8c0512f7a129b6f7ec742b))
* **shell:** collapse the attached shell preamble in user messages ([57e497e](https://github.com/tmac1973/haruspex/commit/57e497e91132558fbf5b0197fcd89fe6e5eceb40))
* **shell:** confirm dialog when Run is clicked on a risky command ([ce81085](https://github.com/tmac1973/haruspex/commit/ce8108544c2a4ae547511806afab73e2c72308a5))
* **shell:** Ctrl+\` swaps focus between terminal and assistant composer ([3d03c49](https://github.com/tmac1973/haruspex/commit/3d03c4948b7b2737ce498d53ff8069f055a04822))
* **shell:** Ctrl+Shift+C / Ctrl+Shift+V + right-click copy/paste ([a534eaf](https://github.com/tmac1973/haruspex/commit/a534eafff2475389c20917935366480077459a5b))
* **shell:** head+tail truncate captured outputs before sending to model ([85a5c5b](https://github.com/tmac1973/haruspex/commit/85a5c5bebea4fe07070e0d61ba461b59b080cedc))
* **shell:** macOS port + in-flight capture + overflow hint ([feeafda](https://github.com/tmac1973/haruspex/commit/feeafda5370605bbb5ad5306d676fbfc001a6b4c))
* **shell:** macOS port + in-flight capture + overflow hint ([33d6479](https://github.com/tmac1973/haruspex/commit/33d647903580e4a9392f5ae7a3dbc6f346553a97))
* **shell:** opt-in fs_write + tighten shell-mode tool allowlist ([7d77013](https://github.com/tmac1973/haruspex/commit/7d770139a579c1958ad039de855613f76aa6e301))
* **shell:** OSC 133 integration + context capture + debug overlay (15b) ([76dd5af](https://github.com/tmac1973/haruspex/commit/76dd5af51be79e9086f8bb4607dcb7497fc3913c))
* **shell:** paste button + risky-command badges (15e) ([977ba83](https://github.com/tmac1973/haruspex/commit/977ba837ebb537f9277b4ddbdb182eb0e489da3f))
* **shell:** placeholder card on non-Linux until cross-platform lands ([1a3479a](https://github.com/tmac1973/haruspex/commit/1a3479ae1d2b7c23694636e2ca79e03bf0792e1f))
* **shell:** Run button on suggested commands + resizable sidebar ([85602d9](https://github.com/tmac1973/haruspex/commit/85602d917c9b477a1dc2161395ed6c77969995a0))
* **shell:** settings section + README + maintenance.md docs (15f) ([d54e06a](https://github.com/tmac1973/haruspex/commit/d54e06a5e32a11e21687fc1845a9b7f48f36f6e8))
* **shell:** shell agent driver + chat sidebar (15d) ([90ae325](https://github.com/tmac1973/haruspex/commit/90ae325b1ccfb0eef6991ea9fa1758efeaa3db17))
* **shell:** Shell tab — interactive terminal + AI troubleshooting sidebar ([cfa3129](https://github.com/tmac1973/haruspex/commit/cfa31292e338d8ec9895a85178b9ef4e1145e163))
* **shell:** shell-mode fs_read tools with absolute paths (15c) ([00d6780](https://github.com/tmac1973/haruspex/commit/00d678032201a2dcb3bb11d68fd41442b832a398))
* **shell:** surface tool calls in the sidebar like the chat tab does ([b095300](https://github.com/tmac1973/haruspex/commit/b0953003e752821341900f39fad6f1642f123e2d))
* **ui:** add AI safety notice to the startup dialog ([22aa6ab](https://github.com/tmac1973/haruspex/commit/22aa6ab357fd4276d760280b98feec2b2075ea44))
* **ui:** keyboard-shortcuts help modal (F1) + document hotkeys ([5317a4e](https://github.com/tmac1973/haruspex/commit/5317a4eba448dae4e7d1f7d550f8b9b158af927e))
* **ui:** keyboard-shortcuts help modal (F1) + document hotkeys ([c2f96f4](https://github.com/tmac1973/haruspex/commit/c2f96f418b83dc2142f153805dfd927c952a21e9))


### Bug Fixes

* **agent:** salvage tool calls Qwen3 wraps in &lt;tool_call&gt;&lt;function=...&gt; form ([f26146b](https://github.com/tmac1973/haruspex/commit/f26146bc8d9b1cfa5ee6d276bc83c71474ae6807))
* **audio:** defensive guards against USB hot-swap state corruption ([929b807](https://github.com/tmac1973/haruspex/commit/929b8070857fcb24f807cc9bdb322fedf5492956))
* **audio:** restore default_input_device for the System Default case ([8289fff](https://github.com/tmac1973/haruspex/commit/8289fffd666bbf7558a69388a5ebb63a23d4895b))
* **shell:** badge now distinguishes "no integration" from "no captures yet" ([00c664e](https://github.com/tmac1973/haruspex/commit/00c664e665779837f507e504469792751150d6e9))
* **shell:** bash hook was eating the C marker for every command after the first ([6b1500a](https://github.com/tmac1973/haruspex/commit/6b1500a04513ac43b518c49d284848f5633b1762))
* **shell:** buffer PTY output until the frontend attaches to avoid a startup-query race ([f6607d3](https://github.com/tmac1973/haruspex/commit/f6607d3ad431d11226496ff65c95ffa34c651342))
* **shell:** capture the real command line and post-command cwd ([43c353f](https://github.com/tmac1973/haruspex/commit/43c353f780d9dc2cfd9089fadb48aa0fe0ced356))
* **shell:** clippy while_let_loop on completed_command_count ([55e1383](https://github.com/tmac1973/haruspex/commit/55e1383912478b5fc6763b9a6cd89c3bc616d53d))
* **shell:** coach the agent away from read-retry loops + double-writes ([596fffc](https://github.com/tmac1973/haruspex/commit/596fffcd5b916f7be1e7299de545318c62bab53b))
* **shell:** harden bash hook and scope context menu to the terminal pane ([5eba813](https://github.com/tmac1973/haruspex/commit/5eba81356e5888509becd258f93646b9fb769edb))
* **shell:** open the sidebar the moment F2 starts recording ([518dce1](https://github.com/tmac1973/haruspex/commit/518dce10afaf603cfb19573d504e6782f06ba3b3))
* **shell:** persist PTY across tab switches ([483da0e](https://github.com/tmac1973/haruspex/commit/483da0e933379095a655153c98058ddd37a290aa))
* **shell:** release F1/F2/F3 from xterm so app hotkeys actually fire ([b92228c](https://github.com/tmac1973/haruspex/commit/b92228cfd76a99027e8ef3f4cea7879a276884c1))
* **shell:** Restart shell button + integration status badge ([8edc254](https://github.com/tmac1973/haruspex/commit/8edc25403dc45b8d8530a5e6e6328483464e4bd4))
* **shell:** show thinking indicator while a turn is processing ([7ef2653](https://github.com/tmac1973/haruspex/commit/7ef26532d051aa6e5ecf73481b9013d8ca3a9c25))
* **shell:** strip comments and inject suggested commands via bracketed paste ([0453317](https://github.com/tmac1973/haruspex/commit/0453317a609edd388ef6ac165cd8ab73c7e3d0a1))
* **shell:** suppress preexec for DEBUG firings about to call our hooks ([df2d17e](https://github.com/tmac1973/haruspex/commit/df2d17ec50102810ce6bf5e609e49cd2fcf6822a))
* **shell:** update context indicator on shell turns ([9a81cd3](https://github.com/tmac1973/haruspex/commit/9a81cd3bd8a5ef9c030ef7fd3c31aa3e80d325a0))
* **ui:** place the help (?) icon next to the settings gear ([0d94e26](https://github.com/tmac1973/haruspex/commit/0d94e26185916fa8f0e82617991f64a965049d0a))


### Code Refactoring

* **shell:** auto-attach recent shell activity instead of explicit submit ([012aba9](https://github.com/tmac1973/haruspex/commit/012aba9c099bf7f3f1915ebeb616c6794af9e7a0))
* **ui:** rename GpuWarningDialog to StartupNoticeDialog ([6e2f75d](https://github.com/tmac1973/haruspex/commit/6e2f75da3d9bff793620437271dd50feb77bc53e))


### Documentation

* add AI safety / hallucination disclaimer to README ([be6d315](https://github.com/tmac1973/haruspex/commit/be6d3154e375404fbbc16bc7dfdabd151484df65))
* **plan:** add phase 15 shell tab plan ([c5282a9](https://github.com/tmac1973/haruspex/commit/c5282a9edea84694689e0463fa8d40e3a5fd8478))
* **readme:** add Jobs tab feature + note sandbox/shell-write default off ([8d39a7e](https://github.com/tmac1973/haruspex/commit/8d39a7e532c3a7574e9b7dcababb71067895fb81))
* **readme:** add Jobs tab feature + note sandbox/shell-write default off ([c8758c0](https://github.com/tmac1973/haruspex/commit/c8758c0ae8a27c0785ed9cd4db0e5ed7fb3646e4))
* **shell:** reconcile macOS/Windows port plans with this session's changes ([7ef7ad1](https://github.com/tmac1973/haruspex/commit/7ef7ad1a4008fe9e61720909b28204f3a92be139))

## [0.1.40](https://github.com/tmac1973/haruspex/compare/v0.1.39...v0.1.40) (2026-05-26)


### Features

* **chat:** click-to-enlarge for inline image thumbnails ([7ca4aea](https://github.com/tmac1973/haruspex/commit/7ca4aea11dfb980d81a355eb5d63cd8f43831f3f))
* **chat:** persist messageSteps to DB so inline images survive restart ([d7a3fb7](https://github.com/tmac1973/haruspex/commit/d7a3fb724fbd509cffdfa3ddf4d1a9ee1f4236bb))
* **jobs:** delete runs from history sidebar ([44c6d38](https://github.com/tmac1973/haruspex/commit/44c6d38537cefb69c2b51cccf457d42282028fb7))
* **jobs:** delete runs from history sidebar — single and bulk ([40d7479](https://github.com/tmac1973/haruspex/commit/40d7479f1c669a0439f10d69cc98d2dea20a8e78))
* **sandbox:** auto-install imports + de-stale tool descriptions ([65069b1](https://github.com/tmac1973/haruspex/commit/65069b1ccaee59d13e02a23e32ac5806fcf16b94))
* **sandbox:** bundle pygame-ce/bokeh/altair workspace wheels (step 2) ([56f9344](https://github.com/tmac1973/haruspex/commit/56f9344893ac2df45a08fdb9b33764d84ff22de3))
* **sandbox:** iframe runtime MVP — protocol, manager, init.py (step 3) ([825895d](https://github.com/tmac1973/haruspex/commit/825895d9581ad36c31fa2fcf7875a0c6b311ee5b))
* **sandbox:** per-chat iframe pool with LRU (step 5) ([a117ccf](https://github.com/tmac1973/haruspex/commit/a117ccf3676e74855067c609058a7e2355819c13))
* **sandbox:** port FS bridge into iframe — save/delete/fetch/sync (step 4) ([9ef58f7](https://github.com/tmac1973/haruspex/commit/9ef58f72fab00e15d184be03a76dfc3e8bd48bd3))
* **sandbox:** render interactive HTML artifacts inline as srcdoc iframes (step E) ([05a9321](https://github.com/tmac1973/haruspex/commit/05a9321d4bf99ddf19616f620bea0fdf97178595))
* **sandbox:** retry-on-ImportError for transitive deps ([e860ddd](https://github.com/tmac1973/haruspex/commit/e860ddd51577053fe762c7cb97c5b52e8dca805c))
* **sandbox:** Run-again + Cancel buttons on run_python steps (step F) ([401a364](https://github.com/tmac1973/haruspex/commit/401a364aa648f8c224f64c5c020af51224533098))
* **sandbox:** spike pygame-ce in Tauri iframe (step 1) ([fc5cc6c](https://github.com/tmac1973/haruspex/commit/fc5cc6c57e7d52d08fdf77ed9e78e9e85238099b))
* **sandbox:** swap run_python / install_package / reset to IframePool (step 6) ([ab5e084](https://github.com/tmac1973/haruspex/commit/ab5e084be6690297a6bd6c1c4408bbd2444fc6da))
* **workspace:** Workspace tab + active-chat wiring (step 7) ([41e78aa](https://github.com/tmac1973/haruspex/commit/41e78aa86efcb5c583be14179b56dac754a696b3))


### Bug Fixes

* **sandbox:** bump default sandbox timeout 30s → 60s ([364ad89](https://github.com/tmac1973/haruspex/commit/364ad899e842556fdcb2f8f6fd64a90098fec8da))
* **sandbox:** package auto-install + phantom-load detector ([18275d8](https://github.com/tmac1973/haruspex/commit/18275d808a02d5b98523f78b1ed57e003876e2ae))
* **sandbox:** route script-bearing _repr_html_ to workspace, not chat ([33cf158](https://github.com/tmac1973/haruspex/commit/33cf158edf9805e622f83c299cf7478be3d7467c))
* **workspace:** always render the stage div so pool.host can attach ([e1f5a5b](https://github.com/tmac1973/haruspex/commit/e1f5a5b31961cbd5d12b9440916c1ac2db1fe676))
* **workspace:** AST-rewrite sync game loops so they don't freeze the UI ([c255d18](https://github.com/tmac1973/haruspex/commit/c255d18935abc89d6239c29e95d3ba1c201cbfc2))
* **workspace:** await external scripts in show_html so plotly works ([4900fcd](https://github.com/tmac1973/haruspex/commit/4900fcd02b743496a7831d9612d5072f1c1fbcd8))
* **workspace:** inherit visibility on active iframe so it hides with tab ([83e9556](https://github.com/tmac1973/haruspex/commit/83e9556c152f2f67491d8b12deea35757d78aba5))
* **workspace:** keep WorkspaceTab mounted so pool iframes stay alive ([a87d045](https://github.com/tmac1973/haruspex/commit/a87d045bbe501c1e138296393d98293845629e93))
* **workspace:** no-op pygame Clock.tick so game loops don't freeze UI ([17839f6](https://github.com/tmac1973/haruspex/commit/17839f6294af64935888eaf251f66e02b044455b))


### Code Refactoring

* **sandbox:** pivot back to Web Worker, drop workspace tab/iframe (steps A–D) ([adeb10e](https://github.com/tmac1973/haruspex/commit/adeb10e0498bc6daa259298b7fcc462fbae55333))


### Documentation

* **plan:** pivot to inline-iframe rendering with Web Worker runtime ([8fb9a62](https://github.com/tmac1973/haruspex/commit/8fb9a62922fda4379e219e6952d4af087d86f31d))
* **plan:** rewrite phase 13 as unified python sandbox ([8c9d8ff](https://github.com/tmac1973/haruspex/commit/8c9d8ff6bb6a7851b0bcb240e83ab7ca426e5cf9))

## [0.1.39](https://github.com/tmac1973/haruspex/compare/v0.1.38...v0.1.39) (2026-05-24)


### Features

* **inference:** app-level queue so chat + jobs don't head-of-line block ([901bdf5](https://github.com/tmac1973/haruspex/commit/901bdf54934ea3425eaac51554b68260ce45f88c))
* **jobs:** add jobs CRUD + editor UI (phase 14 step 2) ([f764f1b](https://github.com/tmac1973/haruspex/commit/f764f1be9ff46b38f01d6d2eda40dd7de950655c))
* **jobs:** crash recovery for orphaned runs (phase 14 step 6) ([21f43a5](https://github.com/tmac1973/haruspex/commit/21f43a5e910c9840718ede0cf51877a2e1883e5b))
* **jobs:** manual single-step run via ephemeral agent loop (phase 14 step 3) ([221b168](https://github.com/tmac1973/haruspex/commit/221b168e96829a712c1b2c3666d15a4926935c8f))
* **jobs:** multi-step pipelines with prior-output prepend (phase 14 step 4) ([56953a3](https://github.com/tmac1973/haruspex/commit/56953a319f782159290d11c0226e8bff4806e343))
* **jobs:** persist runs + browsable history pane (phase 14 step 5) ([e16cf8f](https://github.com/tmac1973/haruspex/commit/e16cf8f429b3725c98d9ee3358766df7c8125e8c))
* **jobs:** Phase 14 — Jobs tab (saved prompts, multi-step pipelines, in-app scheduling) ([6b2dd4c](https://github.com/tmac1973/haruspex/commit/6b2dd4c88d89f1028771bdbe31ad085fbc6ea773))
* **jobs:** scheduler + FIFO queue (phase 14 step 7) ([42ba17f](https://github.com/tmac1973/haruspex/commit/42ba17f9e9559538541bcb77b0a643df7793ae1f))
* **search:** track per-engine statistics with session + lifetime scopes ([c94562d](https://github.com/tmac1973/haruspex/commit/c94562da9f005a0da5fbc97d26d33f5d3445fdc9))


### Bug Fixes

* **agent:** cancel takes effect mid-tool, not just between tool calls ([7de9c22](https://github.com/tmac1973/haruspex/commit/7de9c22cf28961b347e17cd51f858cdc5570e52a))
* **jobs:** clipped Run button + unreadable schedule dropdown ([1fc497a](https://github.com/tmac1973/haruspex/commit/1fc497a105471584c8d1ab253ba878fc9fed64ae))
* **jobs:** Run button enables on first save; working dir is optional ([8b8f140](https://github.com/tmac1973/haruspex/commit/8b8f14023c7102372615d64f9c7fef33cb4549db))
* **jobs:** Run button enables on first save; working dir is optional ([efadcf5](https://github.com/tmac1973/haruspex/commit/efadcf5fd9962f551da99bb9542704a299f7a335))
* **tools:** catch more fs_write_xlsx scaffold patterns ([3458543](https://github.com/tmac1973/haruspex/commit/345854322e00b9931c07c4a7c2838cc246079d72))
* **tools:** reject scaffold input across the other fs_write_* writers ([4984c43](https://github.com/tmac1973/haruspex/commit/4984c430df5863a3038e3eda49fdb4176908fab5))
* **tools:** reject stub spreadsheet input + sharpen fs_write_xlsx description ([1aa75f2](https://github.com/tmac1973/haruspex/commit/1aa75f2b836265aafc953c5b83ca02f75e766585))


### Code Refactoring

* **ui:** add top-level tab shell and extract ChatView ([33ca986](https://github.com/tmac1973/haruspex/commit/33ca98669c4e5d7cbb547b669dd403f1fcfc72b3))


### Documentation

* **jobs:** add phase-14 plan for jobs tab ([0c76f5d](https://github.com/tmac1973/haruspex/commit/0c76f5df2458a2481f2cc158dbf5362ca4cca53d))
* **jobs:** add tooltips across the job editor + scheduler warning ([34624a7](https://github.com/tmac1973/haruspex/commit/34624a7271c1b49f8861907d228c33a0a71facd2))
* **jobs:** polish — prompt-size warning, tab badge, copy, maintenance.md (phase 14 step 8) ([f77569f](https://github.com/tmac1973/haruspex/commit/f77569f72389fb0e94f1d3fdd0a452f5deb49c8e))

## [0.1.38](https://github.com/tmac1973/haruspex/compare/v0.1.37...v0.1.38) (2026-05-23)


### Features

* **feedback:** add in-app feedback button and diagnostics export ([49a2aa1](https://github.com/tmac1973/haruspex/commit/49a2aa1e0d3e206f1e7394534bb215050f3e403e))
* **feedback:** in-app feedback button + diagnostics export ([6c7ad8e](https://github.com/tmac1973/haruspex/commit/6c7ad8e37aa38456f87882544e745c164d478218))
* **settings:** add custom system prompt and make gear icon toggle ([89f76d8](https://github.com/tmac1973/haruspex/commit/89f76d8d3ff97da4798dcb9628102166d5937c3f))
* **settings:** add custom system prompt and make gear icon toggle ([9d7861e](https://github.com/tmac1973/haruspex/commit/9d7861e892f5db7ed4387d8302c8c0e155b8b2ad))
* **settings:** organize into left-rail categories and add per-tab log clear ([7f75d8c](https://github.com/tmac1973/haruspex/commit/7f75d8cc8e22e410851d068bf949d52ec42738a7))
* **settings:** organize into left-rail categories and add per-tab log clear ([7e0dff1](https://github.com/tmac1973/haruspex/commit/7e0dff1cd542fff2ed303d0964cbfc1134b35a0f))


### Bug Fixes

* **agent:** recover when model narrates instead of acting after nudges ([2cde23c](https://github.com/tmac1973/haruspex/commit/2cde23cf23e0a0c0a60c3fc9e2866a8634320bb1))
* **agent:** recover when model narrates instead of acting after nudges ([90fe2fb](https://github.com/tmac1973/haruspex/commit/90fe2fb2ca3e08e1828f6636eb22d7c056830efc))


### Documentation

* **workspace:** add phase-13 plan for interactive Python+HTML tab ([35dcea9](https://github.com/tmac1973/haruspex/commit/35dcea9704af5cb0b4fa3a55bdb5c3bf63db9418))

## [0.1.37](https://github.com/tmac1973/haruspex/compare/v0.1.36...v0.1.37) (2026-05-15)


### Bug Fixes

* **models:** persist active model selection across reloads ([42a2799](https://github.com/tmac1973/haruspex/commit/42a279907b9fad76e3ab5757a68b54a1004a4685))
* **models:** persist active model selection across reloads ([5274c31](https://github.com/tmac1973/haruspex/commit/5274c31c48b79f8343585567edd7a92fd5898d5e))

## [0.1.36](https://github.com/tmac1973/haruspex/compare/v0.1.35...v0.1.36) (2026-05-14)


### Bug Fixes

* **hooks:** make pre-commit work from GUI git clients ([732f90a](https://github.com/tmac1973/haruspex/commit/732f90a63feeb26db1161baa11ddedfdcb78d57a))


### Code Refactoring

* 12-phase codebase refactor ([ade0c52](https://github.com/tmac1973/haruspex/commit/ade0c525e63357ca008010f46496365ab3d1ae43))
* **chat:** decompose sendMessage into named helpers ([4debe65](https://github.com/tmac1973/haruspex/commit/4debe65b87e8d70ea12292bd5d3222bf5db6430d))
* extract shared Modal and ModalButton components ([cd20417](https://github.com/tmac1973/haruspex/commit/cd204171d54b16fa0e730415191d37c083d1212d))
* extract sidecar_utils for shared infra ([46d90dd](https://github.com/tmac1973/haruspex/commit/46d90dd38d3311b221ef299699c205c12a376bbc))
* **fs_tools:** complete module split — docx/odt/pptx/odp/pdf_write ([fb463cf](https://github.com/tmac1973/haruspex/commit/fb463cf3a4ae61e2bcbf385560506d68eeed8f79))
* **fs_tools:** decompose build_pptx and slim build_pdf ([75f58b0](https://github.com/tmac1973/haruspex/commit/75f58b024b2044700cf5c5b8039eaf8a9aac7b3c))
* **fs_tools:** extract path, images, markdown_inline modules ([7a83453](https://github.com/tmac1973/haruspex/commit/7a83453f8cc357fea48a9126675ffb4c0e7a8bf7))
* **fs_tools:** extract text, pdf_read, download, xlsx modules ([faddd20](https://github.com/tmac1973/haruspex/commit/faddd201acac9710790bb0bf334d97285a6bbed7))
* **loop:** extract NudgeState class ([faf1217](https://github.com/tmac1973/haruspex/commit/faf1217c9490dd500d2d4ce5518a40586c1732d4))
* **loop:** extract runIteration + LoopContext + LoopState ([26bebdb](https://github.com/tmac1973/haruspex/commit/26bebdbabb5a92a903cdb543da1d717a585bcd87))
* polish pass — eslint guardrails, error surfacing, helpers ([17c7661](https://github.com/tmac1973/haruspex/commit/17c7661526b3aab0e857563ea8d3ac0eed45fdc7))
* **proxy:** split proxy.rs into module tree ([a865bed](https://github.com/tmac1973/haruspex/commit/a865bedae2f4460155baf0cd5df554878ac1234b))
* **routes:** extract ConversationSidebar component ([6c0b4c1](https://github.com/tmac1973/haruspex/commit/6c0b4c11c20e02af338144606e4af5e55d4092e2))
* **server:** extract log_classifier module ([daa2dbd](https://github.com/tmac1973/haruspex/commit/daa2dbd15eaddde588f59d610e45036205c8c10f))
* **settings:** extract EmailSection and ModelsSection ([8435d07](https://github.com/tmac1973/haruspex/commit/8435d07432f0c626c84888c804227b52156d2846))
* **tools:** extract _helpers + adopt writeExecutor / SHEETS_SCHEMA ([d2de0f9](https://github.com/tmac1973/haruspex/commit/d2de0f97282cafc399756d5a65f81012ab993429))


### Documentation

* add 2026-05-14 audits and 12-phase refactor plan ([f0b3bb1](https://github.com/tmac1973/haruspex/commit/f0b3bb1c4349fdb22a87acafc24728bc3500709d))
* add maintenance.md post-refactor guide ([15c30da](https://github.com/tmac1973/haruspex/commit/15c30dad05ff7467ec82b87d35a2dcb67a82e876))
* broaden web research feature description in README ([739225f](https://github.com/tmac1973/haruspex/commit/739225f2d7c9e7d3b3be77fbbe5c074fa2bef5ac))
* trim and restructure README ([339754b](https://github.com/tmac1973/haruspex/commit/339754b591e3298084e75cf57d94b2cfa7e6c990))

## [0.1.35](https://github.com/tmac1973/haruspex/compare/v0.1.34...v0.1.35) (2026-05-14)


### Features

* add HTTP/HTTPS proxy configuration ([4131287](https://github.com/tmac1973/haruspex/commit/413128754d9089cb9b3e424d37c769b93e502465))
* **agent:** image embedding, python lint, sampling tweaks ([d328f43](https://github.com/tmac1973/haruspex/commit/d328f43e7594f7720078b0fb7499b3bd5807bb9c))
* **agent:** image embedding, python lint, sampling tweaks ([395515a](https://github.com/tmac1973/haruspex/commit/395515a3c130e8e4f72ba4b455797d8c4884a133))
* **agent:** nudge after 3 consecutive run_python failures ([0acda1a](https://github.com/tmac1973/haruspex/commit/0acda1aa6841635bc4f5771a8c4390ce9ba4bba0))
* **chat:** clickable inline citations with paywall and quality guards ([209867b](https://github.com/tmac1973/haruspex/commit/209867b1c6791460e2bdb1164e980cf88d763a11))
* global working dir + per-message tok/s indicator ([65a18e6](https://github.com/tmac1973/haruspex/commit/65a18e69a725f2a8acd06a7a36c3724420feb7a5))
* HTTP proxy config, copy buttons, plus citation and UI fixes ([ca44f6c](https://github.com/tmac1973/haruspex/commit/ca44f6c8db8ca386de7f230291bae304cbba8990))
* optionally retain previous turn's tool results in context ([ee37c05](https://github.com/tmac1973/haruspex/commit/ee37c0572d2f622985e4e164f39b6583024655aa))
* optionally retain previous turn's tool results in context ([e4cfd09](https://github.com/tmac1973/haruspex/commit/e4cfd09160754e4de2701342d34cc11d8d84f5c9))
* replace default Tauri icon with Piacenza Bronze Liver ([c74ca77](https://github.com/tmac1973/haruspex/commit/c74ca7768db455c9b5c69e2b45b6880702fe3a86))
* **sandbox:** bidirectional working-dir ↔ MEMFS sync before each run ([3d0e9b4](https://github.com/tmac1973/haruspex/commit/3d0e9b4201949a8fc7c6e5a90c0367863cdf535e))
* **sandbox:** expose run_python / reset_python / install_package ([bdf624a](https://github.com/tmac1973/haruspex/commit/bdf624a8d1278d7b34cdaa7caffa79f581721d40))
* **sandbox:** gate legacy fs_write_pdf/pptx on sandbox setting; default off ([c084ea2](https://github.com/tmac1973/haruspex/commit/c084ea250d042945a3e08c7f32824708c78083d7))
* **sandbox:** haruspex.save Python bridge for binary writes ([2febdd9](https://github.com/tmac1973/haruspex/commit/2febdd93b39400d9a8bcb8235604fdb57a79e831))
* **sandbox:** mirror memfs ↔ host writes, deletes, and workdir changes ([959df16](https://github.com/tmac1973/haruspex/commit/959df169955d04f044ef4e54802da0fb664a1aab))
* **sandbox:** patch builtins.open so native Python writes reach disk ([130a68c](https://github.com/tmac1973/haruspex/commit/130a68ca70c7292cfc3fe8347c39c0f2b45119b0))
* **sandbox:** pdf/pptx via fpdf2 + python-pptx in pyodide sandbox ([02dbbba](https://github.com/tmac1973/haruspex/commit/02dbbba164b6ed454ac7a1874a4c28ba5036643b))
* **sandbox:** pdf/pptx via python-pptx + fpdf2, behind sandbox toggle ([e3da620](https://github.com/tmac1973/haruspex/commit/e3da620d3d49dc63066cce81ca61b6aeb7c2a507))
* **sandbox:** per-chat approval modal before run_python ([55635cc](https://github.com/tmac1973/haruspex/commit/55635ccee5800812db5a8fcf1acc908496705c3d))
* **sandbox:** restore Python session on chat switch via tool-call replay ([579815d](https://github.com/tmac1973/haruspex/commit/579815d4567d24986aceb0d7bf7e75fb877e6e68))
* **sandbox:** rich artifacts — matplotlib plots + DataFrame tables ([fdada71](https://github.com/tmac1973/haruspex/commit/fdada71507edbe9b4b89d4c499b383406b61237b))
* **sandbox:** route pyodide.http.pyfetch through Rust + app proxy ([c7f06c7](https://github.com/tmac1973/haruspex/commit/c7f06c731a89b7d28a90c2de1d5ef4c2732ca568))
* **sandbox:** settings panel — enable toggle, approval mode, timeout ([5d73b9f](https://github.com/tmac1973/haruspex/commit/5d73b9f719ed418f76a9f6e8f08c21ce1180539e))
* **sandbox:** syntax-highlight run_python code in tool-step view + global hljs theme ([75c5420](https://github.com/tmac1973/haruspex/commit/75c5420b70fea67016d734a0b42f9dec6228ad24))
* **sandbox:** system-prompt file-I/O guidance, gated on sandbox + workdir ([b6a6a43](https://github.com/tmac1973/haruspex/commit/b6a6a43eb8685fb4b6c7ae9b0eac050efe914d21))
* **sandbox:** worker scaffolding + cooperative interrupt ([99a5fea](https://github.com/tmac1973/haruspex/commit/99a5fea4d32447bb73b18cd63f2f6f39eafaf7c0))
* **server:** surface CPU fallback in UI with restart and dismiss ([eec6a5c](https://github.com/tmac1973/haruspex/commit/eec6a5c3abe7362422bc2559a9b90d0d2171ae25))
* show app version in header and window title ([e53b0a6](https://github.com/tmac1973/haruspex/commit/e53b0a64ddd4fafb174d68dd28be0cdaa7b033df))
* **ui:** add copy-to-clipboard buttons on messages and search details ([70d89cc](https://github.com/tmac1973/haruspex/commit/70d89cc6c00325889a9dc5ab08b746f4a0c48454))
* **ui:** add pretty/raw toggle to debug and tools log viewers ([e5af341](https://github.com/tmac1973/haruspex/commit/e5af3412e0a624eeca5388a714d1428d07baae46))
* **ui:** per-step log accordion + collapsible failed code blocks ([16611ba](https://github.com/tmac1973/haruspex/commit/16611bac80812c3b441ee1517fda32f1c8c94bd7))
* **ui:** pretty/raw toggle for debug and tools log viewers ([abdb62d](https://github.com/tmac1973/haruspex/commit/abdb62d44d5f574b21598ea23231281c9111bcd3))
* **ui:** show "new version available" link and indent code/log boxes ([98cb72e](https://github.com/tmac1973/haruspex/commit/98cb72ee3c84b50e8a74d1eb1785e2f3f5e89f50))
* **ui:** show per-message tokens-per-second indicator ([f0dc987](https://github.com/tmac1973/haruspex/commit/f0dc9875f4c6850a3738f15afb8dc83c2f8a00c5))
* **ui:** show remote model in header badge + reasoning toggle ([4e3c9b6](https://github.com/tmac1973/haruspex/commit/4e3c9b62a0be720facfb4c81eea5d19119b7c70e))
* **ui:** show remote model name in header badge and add reasoning toggle ([d86b54f](https://github.com/tmac1973/haruspex/commit/d86b54fb5f2dea5a4c19ed10cef40a6762be2ea2))
* **workdir:** make working directory a global persisted state ([4b0e7a6](https://github.com/tmac1973/haruspex/commit/4b0e7a6d5487ddaa19cd20ee5e795dc61a44b941))


### Bug Fixes

* **agent:** commit non-stream answer when no tools were used ([417d5a4](https://github.com/tmac1973/haruspex/commit/417d5a486e075d52aeebe1ef6a06891cc5972505))
* AppImage link clicks and koko TTS read-only filesystem panic ([b2bd2e8](https://github.com/tmac1973/haruspex/commit/b2bd2e813d1390e84816f63f190cbf507df68a59))
* **audio:** use device's native config for mic capture on Windows ([fac07bb](https://github.com/tmac1973/haruspex/commit/fac07bbed47c31e3bd5ed77bdd69e021068cfa4f))
* **build:** bundle homebrew dylibs into macOS sidecars ([0ab090f](https://github.com/tmac1973/haruspex/commit/0ab090f95837c7a536c5fbcf7b4e85185739a2e4))
* **build:** disable -march=native in sidecar builds ([fa45a9f](https://github.com/tmac1973/haruspex/commit/fa45a9f25604e20677efe3fb5e24f49874d713e5))
* **build:** emit web workers as ES modules ([ba6b099](https://github.com/tmac1973/haruspex/commit/ba6b099b2d318926ac925ef6879b63e44a46bb99))
* **build:** emit web workers as ES modules ([576a9b6](https://github.com/tmac1973/haruspex/commit/576a9b6bbe4c8dd11a6ecd8cb3d813aea1748248))
* **build:** re-sign sidecars and dylibs after install_name_tool ([26a1572](https://github.com/tmac1973/haruspex/commit/26a157221f530b756942aef3a8bf12f1ac48db84))
* **build:** re-sign sidecars and dylibs after install_name_tool ([8ae6fea](https://github.com/tmac1973/haruspex/commit/8ae6feacc9ae7329906e188ca85a4aca70b438d3))
* **ci:** drop --offline and --workspace from Cargo.lock sync ([7d5df0b](https://github.com/tmac1973/haruspex/commit/7d5df0b7b7455d4bb951bbbaf4f2b160db0e2d42))
* **ci:** use plain vX.Y.Z tags in release-please ([8cf0249](https://github.com/tmac1973/haruspex/commit/8cf0249f24e5fa3d3c58a259bf3cdcb31620dc01))
* **inference:** show only enabled toolchest models in the picker ([54a4a58](https://github.com/tmac1973/haruspex/commit/54a4a588b642d34b3012315370e53f34a0f39e06))
* **inference:** show only enabled toolchest models in the picker ([3b1581b](https://github.com/tmac1973/haruspex/commit/3b1581bce64ecdf583002a0b130cba9bc7a4565d))
* **markdown:** drop unresolvable image refs from rendered chat content ([bf74d6c](https://github.com/tmac1973/haruspex/commit/bf74d6cfd3bd8502a6de0b82f95cb8fd29629aea))
* move searchSteps and sourceUrls to per-conversation state ([035ed06](https://github.com/tmac1973/haruspex/commit/035ed06c44c7174aa23b06ab41494cb7aefc7ed1))
* refresh context indicator on inference backend switch ([af5f9f3](https://github.com/tmac1973/haruspex/commit/af5f9f339650e060b9fd84c6a2c38eccfea23609))
* remote status race, link handling, and agent-loop diagnostics ([08840b6](https://github.com/tmac1973/haruspex/commit/08840b66aa7011cb746975ee2ef4770c2250d337))
* remote status race, link handling, and agent-loop diagnostics ([bbdf5b9](https://github.com/tmac1973/haruspex/commit/bbdf5b9b04dbfca78733d58fac9a4db822b7d591))
* restore citation example and anchor text instruction in system prompt ([ef08d33](https://github.com/tmac1973/haruspex/commit/ef08d336e6371699dc68e3b77e3603f48ef5c748))
* restore mandatory citation instructions in system prompt ([246108e](https://github.com/tmac1973/haruspex/commit/246108ea634855c80bfc556537aa3c63563038b9))
* **sandbox:** clear live searchSteps on commit to avoid doubled artifacts ([2e50ab2](https://github.com/tmac1973/haruspex/commit/2e50ab2a19b0218179b7b4bcb269cf511e7ac873))
* **sandbox:** collapse pyfetch-pattern error to single line — \n breaks Python parser ([235bc24](https://github.com/tmac1973/haruspex/commit/235bc24d476e8dda3c7d36fd3ef3ac5e68bf43ae))
* **sandbox:** copy artifact bytes into JS-owned buffer before postMessage ([cadc6d2](https://github.com/tmac1973/haruspex/commit/cadc6d2f507e8da9d6723cba83a89f8d74642bb0))
* **sandbox:** include full pyfetch await pattern in the urllib-blocked error ([1159c7d](https://github.com/tmac1973/haruspex/commit/1159c7d70159445e549d29b66218e7e645b5849a))
* **sandbox:** load packages from Pyodide CDN, preload micropip ([e258184](https://github.com/tmac1973/haruspex/commit/e25818411e87a4c6ec21e87d81e21d8e4e7174d6))
* **sandbox:** load pyodide via npm package instead of /public import ([f2ee2e8](https://github.com/tmac1973/haruspex/commit/f2ee2e8b21159f63fc08de966e94a31660492ddd))
* **sandbox:** patch urllib/requests/httpx via pyodide-http so native HTTP works ([192e86e](https://github.com/tmac1973/haruspex/commit/192e86e3b9a324771c5ff7016ad958cdea8c5517))
* **sandbox:** persist completed search steps under their assistant message ([5599e34](https://github.com/tmac1973/haruspex/commit/5599e34b118e5c2374868f3c0e18f12fc7ba681a))
* **sandbox:** point read-side FileNotFoundError at fs_read_* tools ([688f5e3](https://github.com/tmac1973/haruspex/commit/688f5e380dde78a0659c933c180a8a483d617808))
* **sandbox:** point urllib at pyfetch with a specific error when proxy on ([e32a726](https://github.com/tmac1973/haruspex/commit/e32a726e8d81ee3e724400bfe939cbb3739da270))
* **sandbox:** re-append newline to batched Pyodide stdout/stderr ([42e5221](https://github.com/tmac1973/haruspex/commit/42e5221bc9107da70d73f361142214c80e459e09))
* **sandbox:** skip pyodide-http patch when an app proxy is configured ([1f21d7b](https://github.com/tmac1973/haruspex/commit/1f21d7b57f21a72bd6c78ac549fc8c20b3e44223))
* **ui:** make email provider dropdown readable ([550cb60](https://github.com/tmac1973/haruspex/commit/550cb6035d62d72eaaed10147cde81e78f14c52c))
* **ui:** prevent sidebar scrollbar from covering chat delete button ([89acea3](https://github.com/tmac1973/haruspex/commit/89acea3ab1a6087fbfcf8ae199e98bc3b5de07d5))

## [0.1.34](https://github.com/tmac1973/haruspex/compare/v0.1.33...v0.1.34) (2026-05-14)


### Features

* **agent:** image embedding, python lint, sampling tweaks ([d328f43](https://github.com/tmac1973/haruspex/commit/d328f43e7594f7720078b0fb7499b3bd5807bb9c))
* **agent:** image embedding, python lint, sampling tweaks ([395515a](https://github.com/tmac1973/haruspex/commit/395515a3c130e8e4f72ba4b455797d8c4884a133))
* **ui:** add pretty/raw toggle to debug and tools log viewers ([e5af341](https://github.com/tmac1973/haruspex/commit/e5af3412e0a624eeca5388a714d1428d07baae46))
* **ui:** pretty/raw toggle for debug and tools log viewers ([abdb62d](https://github.com/tmac1973/haruspex/commit/abdb62d44d5f574b21598ea23231281c9111bcd3))

## [0.1.33](https://github.com/tmac1973/haruspex/compare/v0.1.32...v0.1.33) (2026-05-13)


### Features

* **ui:** show remote model in header badge + reasoning toggle ([4e3c9b6](https://github.com/tmac1973/haruspex/commit/4e3c9b62a0be720facfb4c81eea5d19119b7c70e))
* **ui:** show remote model name in header badge and add reasoning toggle ([d86b54f](https://github.com/tmac1973/haruspex/commit/d86b54fb5f2dea5a4c19ed10cef40a6762be2ea2))

## [0.1.32](https://github.com/tmac1973/haruspex/compare/v0.1.31...v0.1.32) (2026-05-12)


### Bug Fixes

* **build:** emit web workers as ES modules ([ba6b099](https://github.com/tmac1973/haruspex/commit/ba6b099b2d318926ac925ef6879b63e44a46bb99))
* **build:** emit web workers as ES modules ([576a9b6](https://github.com/tmac1973/haruspex/commit/576a9b6bbe4c8dd11a6ecd8cb3d813aea1748248))

## [0.1.31](https://github.com/tmac1973/haruspex/compare/v0.1.30...v0.1.31) (2026-05-12)


### Features

* **agent:** nudge after 3 consecutive run_python failures ([0acda1a](https://github.com/tmac1973/haruspex/commit/0acda1aa6841635bc4f5771a8c4390ce9ba4bba0))
* global working dir + per-message tok/s indicator ([65a18e6](https://github.com/tmac1973/haruspex/commit/65a18e69a725f2a8acd06a7a36c3724420feb7a5))
* replace default Tauri icon with Piacenza Bronze Liver ([c74ca77](https://github.com/tmac1973/haruspex/commit/c74ca7768db455c9b5c69e2b45b6880702fe3a86))
* **sandbox:** bidirectional working-dir ↔ MEMFS sync before each run ([3d0e9b4](https://github.com/tmac1973/haruspex/commit/3d0e9b4201949a8fc7c6e5a90c0367863cdf535e))
* **sandbox:** expose run_python / reset_python / install_package ([bdf624a](https://github.com/tmac1973/haruspex/commit/bdf624a8d1278d7b34cdaa7caffa79f581721d40))
* **sandbox:** gate legacy fs_write_pdf/pptx on sandbox setting; default off ([c084ea2](https://github.com/tmac1973/haruspex/commit/c084ea250d042945a3e08c7f32824708c78083d7))
* **sandbox:** haruspex.save Python bridge for binary writes ([2febdd9](https://github.com/tmac1973/haruspex/commit/2febdd93b39400d9a8bcb8235604fdb57a79e831))
* **sandbox:** mirror memfs ↔ host writes, deletes, and workdir changes ([959df16](https://github.com/tmac1973/haruspex/commit/959df169955d04f044ef4e54802da0fb664a1aab))
* **sandbox:** patch builtins.open so native Python writes reach disk ([130a68c](https://github.com/tmac1973/haruspex/commit/130a68ca70c7292cfc3fe8347c39c0f2b45119b0))
* **sandbox:** pdf/pptx via fpdf2 + python-pptx in pyodide sandbox ([02dbbba](https://github.com/tmac1973/haruspex/commit/02dbbba164b6ed454ac7a1874a4c28ba5036643b))
* **sandbox:** pdf/pptx via python-pptx + fpdf2, behind sandbox toggle ([e3da620](https://github.com/tmac1973/haruspex/commit/e3da620d3d49dc63066cce81ca61b6aeb7c2a507))
* **sandbox:** per-chat approval modal before run_python ([55635cc](https://github.com/tmac1973/haruspex/commit/55635ccee5800812db5a8fcf1acc908496705c3d))
* **sandbox:** restore Python session on chat switch via tool-call replay ([579815d](https://github.com/tmac1973/haruspex/commit/579815d4567d24986aceb0d7bf7e75fb877e6e68))
* **sandbox:** rich artifacts — matplotlib plots + DataFrame tables ([fdada71](https://github.com/tmac1973/haruspex/commit/fdada71507edbe9b4b89d4c499b383406b61237b))
* **sandbox:** route pyodide.http.pyfetch through Rust + app proxy ([c7f06c7](https://github.com/tmac1973/haruspex/commit/c7f06c731a89b7d28a90c2de1d5ef4c2732ca568))
* **sandbox:** settings panel — enable toggle, approval mode, timeout ([5d73b9f](https://github.com/tmac1973/haruspex/commit/5d73b9f719ed418f76a9f6e8f08c21ce1180539e))
* **sandbox:** syntax-highlight run_python code in tool-step view + global hljs theme ([75c5420](https://github.com/tmac1973/haruspex/commit/75c5420b70fea67016d734a0b42f9dec6228ad24))
* **sandbox:** system-prompt file-I/O guidance, gated on sandbox + workdir ([b6a6a43](https://github.com/tmac1973/haruspex/commit/b6a6a43eb8685fb4b6c7ae9b0eac050efe914d21))
* **sandbox:** worker scaffolding + cooperative interrupt ([99a5fea](https://github.com/tmac1973/haruspex/commit/99a5fea4d32447bb73b18cd63f2f6f39eafaf7c0))
* **ui:** per-step log accordion + collapsible failed code blocks ([16611ba](https://github.com/tmac1973/haruspex/commit/16611bac80812c3b441ee1517fda32f1c8c94bd7))
* **ui:** show "new version available" link and indent code/log boxes ([98cb72e](https://github.com/tmac1973/haruspex/commit/98cb72ee3c84b50e8a74d1eb1785e2f3f5e89f50))
* **ui:** show per-message tokens-per-second indicator ([f0dc987](https://github.com/tmac1973/haruspex/commit/f0dc9875f4c6850a3738f15afb8dc83c2f8a00c5))
* **workdir:** make working directory a global persisted state ([4b0e7a6](https://github.com/tmac1973/haruspex/commit/4b0e7a6d5487ddaa19cd20ee5e795dc61a44b941))


### Bug Fixes

* **markdown:** drop unresolvable image refs from rendered chat content ([bf74d6c](https://github.com/tmac1973/haruspex/commit/bf74d6cfd3bd8502a6de0b82f95cb8fd29629aea))
* **sandbox:** clear live searchSteps on commit to avoid doubled artifacts ([2e50ab2](https://github.com/tmac1973/haruspex/commit/2e50ab2a19b0218179b7b4bcb269cf511e7ac873))
* **sandbox:** collapse pyfetch-pattern error to single line — \n breaks Python parser ([235bc24](https://github.com/tmac1973/haruspex/commit/235bc24d476e8dda3c7d36fd3ef3ac5e68bf43ae))
* **sandbox:** copy artifact bytes into JS-owned buffer before postMessage ([cadc6d2](https://github.com/tmac1973/haruspex/commit/cadc6d2f507e8da9d6723cba83a89f8d74642bb0))
* **sandbox:** include full pyfetch await pattern in the urllib-blocked error ([1159c7d](https://github.com/tmac1973/haruspex/commit/1159c7d70159445e549d29b66218e7e645b5849a))
* **sandbox:** load packages from Pyodide CDN, preload micropip ([e258184](https://github.com/tmac1973/haruspex/commit/e25818411e87a4c6ec21e87d81e21d8e4e7174d6))
* **sandbox:** load pyodide via npm package instead of /public import ([f2ee2e8](https://github.com/tmac1973/haruspex/commit/f2ee2e8b21159f63fc08de966e94a31660492ddd))
* **sandbox:** patch urllib/requests/httpx via pyodide-http so native HTTP works ([192e86e](https://github.com/tmac1973/haruspex/commit/192e86e3b9a324771c5ff7016ad958cdea8c5517))
* **sandbox:** persist completed search steps under their assistant message ([5599e34](https://github.com/tmac1973/haruspex/commit/5599e34b118e5c2374868f3c0e18f12fc7ba681a))
* **sandbox:** point read-side FileNotFoundError at fs_read_* tools ([688f5e3](https://github.com/tmac1973/haruspex/commit/688f5e380dde78a0659c933c180a8a483d617808))
* **sandbox:** point urllib at pyfetch with a specific error when proxy on ([e32a726](https://github.com/tmac1973/haruspex/commit/e32a726e8d81ee3e724400bfe939cbb3739da270))
* **sandbox:** re-append newline to batched Pyodide stdout/stderr ([42e5221](https://github.com/tmac1973/haruspex/commit/42e5221bc9107da70d73f361142214c80e459e09))
* **sandbox:** skip pyodide-http patch when an app proxy is configured ([1f21d7b](https://github.com/tmac1973/haruspex/commit/1f21d7b57f21a72bd6c78ac549fc8c20b3e44223))

## [0.1.30](https://github.com/tmac1973/haruspex/compare/v0.1.29...v0.1.30) (2026-05-09)


### Features

* add HTTP/HTTPS proxy configuration ([4131287](https://github.com/tmac1973/haruspex/commit/413128754d9089cb9b3e424d37c769b93e502465))
* **chat:** clickable inline citations with paywall and quality guards ([209867b](https://github.com/tmac1973/haruspex/commit/209867b1c6791460e2bdb1164e980cf88d763a11))
* HTTP proxy config, copy buttons, plus citation and UI fixes ([ca44f6c](https://github.com/tmac1973/haruspex/commit/ca44f6c8db8ca386de7f230291bae304cbba8990))
* optionally retain previous turn's tool results in context ([ee37c05](https://github.com/tmac1973/haruspex/commit/ee37c0572d2f622985e4e164f39b6583024655aa))
* optionally retain previous turn's tool results in context ([e4cfd09](https://github.com/tmac1973/haruspex/commit/e4cfd09160754e4de2701342d34cc11d8d84f5c9))
* **server:** surface CPU fallback in UI with restart and dismiss ([eec6a5c](https://github.com/tmac1973/haruspex/commit/eec6a5c3abe7362422bc2559a9b90d0d2171ae25))
* show app version in header and window title ([e53b0a6](https://github.com/tmac1973/haruspex/commit/e53b0a64ddd4fafb174d68dd28be0cdaa7b033df))
* **ui:** add copy-to-clipboard buttons on messages and search details ([70d89cc](https://github.com/tmac1973/haruspex/commit/70d89cc6c00325889a9dc5ab08b746f4a0c48454))


### Bug Fixes

* **agent:** commit non-stream answer when no tools were used ([417d5a4](https://github.com/tmac1973/haruspex/commit/417d5a486e075d52aeebe1ef6a06891cc5972505))
* AppImage link clicks and koko TTS read-only filesystem panic ([b2bd2e8](https://github.com/tmac1973/haruspex/commit/b2bd2e813d1390e84816f63f190cbf507df68a59))
* **audio:** use device's native config for mic capture on Windows ([fac07bb](https://github.com/tmac1973/haruspex/commit/fac07bbed47c31e3bd5ed77bdd69e021068cfa4f))
* **build:** bundle homebrew dylibs into macOS sidecars ([0ab090f](https://github.com/tmac1973/haruspex/commit/0ab090f95837c7a536c5fbcf7b4e85185739a2e4))
* **build:** disable -march=native in sidecar builds ([fa45a9f](https://github.com/tmac1973/haruspex/commit/fa45a9f25604e20677efe3fb5e24f49874d713e5))
* **build:** re-sign sidecars and dylibs after install_name_tool ([26a1572](https://github.com/tmac1973/haruspex/commit/26a157221f530b756942aef3a8bf12f1ac48db84))
* **build:** re-sign sidecars and dylibs after install_name_tool ([8ae6fea](https://github.com/tmac1973/haruspex/commit/8ae6feacc9ae7329906e188ca85a4aca70b438d3))
* **ci:** drop --offline and --workspace from Cargo.lock sync ([7d5df0b](https://github.com/tmac1973/haruspex/commit/7d5df0b7b7455d4bb951bbbaf4f2b160db0e2d42))
* **ci:** use plain vX.Y.Z tags in release-please ([8cf0249](https://github.com/tmac1973/haruspex/commit/8cf0249f24e5fa3d3c58a259bf3cdcb31620dc01))
* **inference:** show only enabled toolchest models in the picker ([54a4a58](https://github.com/tmac1973/haruspex/commit/54a4a588b642d34b3012315370e53f34a0f39e06))
* **inference:** show only enabled toolchest models in the picker ([3b1581b](https://github.com/tmac1973/haruspex/commit/3b1581bce64ecdf583002a0b130cba9bc7a4565d))
* move searchSteps and sourceUrls to per-conversation state ([035ed06](https://github.com/tmac1973/haruspex/commit/035ed06c44c7174aa23b06ab41494cb7aefc7ed1))
* refresh context indicator on inference backend switch ([af5f9f3](https://github.com/tmac1973/haruspex/commit/af5f9f339650e060b9fd84c6a2c38eccfea23609))
* remote status race, link handling, and agent-loop diagnostics ([08840b6](https://github.com/tmac1973/haruspex/commit/08840b66aa7011cb746975ee2ef4770c2250d337))
* remote status race, link handling, and agent-loop diagnostics ([bbdf5b9](https://github.com/tmac1973/haruspex/commit/bbdf5b9b04dbfca78733d58fac9a4db822b7d591))
* restore citation example and anchor text instruction in system prompt ([ef08d33](https://github.com/tmac1973/haruspex/commit/ef08d336e6371699dc68e3b77e3603f48ef5c748))
* restore mandatory citation instructions in system prompt ([246108e](https://github.com/tmac1973/haruspex/commit/246108ea634855c80bfc556537aa3c63563038b9))
* **ui:** make email provider dropdown readable ([550cb60](https://github.com/tmac1973/haruspex/commit/550cb6035d62d72eaaed10147cde81e78f14c52c))
* **ui:** prevent sidebar scrollbar from covering chat delete button ([89acea3](https://github.com/tmac1973/haruspex/commit/89acea3ab1a6087fbfcf8ae199e98bc3b5de07d5))

## [0.1.29](https://github.com/tmac1973/haruspex/compare/v0.1.28...v0.1.29) (2026-05-09)


### Bug Fixes

* **inference:** show only enabled toolchest models in the picker ([54a4a58](https://github.com/tmac1973/haruspex/commit/54a4a588b642d34b3012315370e53f34a0f39e06))
* **inference:** show only enabled toolchest models in the picker ([3b1581b](https://github.com/tmac1973/haruspex/commit/3b1581bce64ecdf583002a0b130cba9bc7a4565d))

## [0.1.28](https://github.com/tmac1973/haruspex/compare/v0.1.27...v0.1.28) (2026-05-04)


### Features

* optionally retain previous turn's tool results in context ([ee37c05](https://github.com/tmac1973/haruspex/commit/ee37c0572d2f622985e4e164f39b6583024655aa))
* optionally retain previous turn's tool results in context ([e4cfd09](https://github.com/tmac1973/haruspex/commit/e4cfd09160754e4de2701342d34cc11d8d84f5c9))


### Bug Fixes

* refresh context indicator on inference backend switch ([af5f9f3](https://github.com/tmac1973/haruspex/commit/af5f9f339650e060b9fd84c6a2c38eccfea23609))

## [0.1.27](https://github.com/tmac1973/haruspex/compare/v0.1.26...v0.1.27) (2026-05-01)


### Bug Fixes

* AppImage link clicks and koko TTS read-only filesystem panic ([b2bd2e8](https://github.com/tmac1973/haruspex/commit/b2bd2e813d1390e84816f63f190cbf507df68a59))

## [0.1.26](https://github.com/tmac1973/haruspex/compare/v0.1.25...v0.1.26) (2026-04-29)


### Features

* add HTTP/HTTPS proxy configuration ([4131287](https://github.com/tmac1973/haruspex/commit/413128754d9089cb9b3e424d37c769b93e502465))
* **chat:** clickable inline citations with paywall and quality guards ([209867b](https://github.com/tmac1973/haruspex/commit/209867b1c6791460e2bdb1164e980cf88d763a11))
* HTTP proxy config, copy buttons, plus citation and UI fixes ([ca44f6c](https://github.com/tmac1973/haruspex/commit/ca44f6c8db8ca386de7f230291bae304cbba8990))
* **server:** surface CPU fallback in UI with restart and dismiss ([eec6a5c](https://github.com/tmac1973/haruspex/commit/eec6a5c3abe7362422bc2559a9b90d0d2171ae25))
* show app version in header and window title ([e53b0a6](https://github.com/tmac1973/haruspex/commit/e53b0a64ddd4fafb174d68dd28be0cdaa7b033df))
* **ui:** add copy-to-clipboard buttons on messages and search details ([70d89cc](https://github.com/tmac1973/haruspex/commit/70d89cc6c00325889a9dc5ab08b746f4a0c48454))


### Bug Fixes

* **agent:** commit non-stream answer when no tools were used ([417d5a4](https://github.com/tmac1973/haruspex/commit/417d5a486e075d52aeebe1ef6a06891cc5972505))
* **audio:** use device's native config for mic capture on Windows ([fac07bb](https://github.com/tmac1973/haruspex/commit/fac07bbed47c31e3bd5ed77bdd69e021068cfa4f))
* **build:** bundle homebrew dylibs into macOS sidecars ([0ab090f](https://github.com/tmac1973/haruspex/commit/0ab090f95837c7a536c5fbcf7b4e85185739a2e4))
* **build:** disable -march=native in sidecar builds ([fa45a9f](https://github.com/tmac1973/haruspex/commit/fa45a9f25604e20677efe3fb5e24f49874d713e5))
* **build:** re-sign sidecars and dylibs after install_name_tool ([26a1572](https://github.com/tmac1973/haruspex/commit/26a157221f530b756942aef3a8bf12f1ac48db84))
* **build:** re-sign sidecars and dylibs after install_name_tool ([8ae6fea](https://github.com/tmac1973/haruspex/commit/8ae6feacc9ae7329906e188ca85a4aca70b438d3))
* **ci:** drop --offline and --workspace from Cargo.lock sync ([7d5df0b](https://github.com/tmac1973/haruspex/commit/7d5df0b7b7455d4bb951bbbaf4f2b160db0e2d42))
* **ci:** use plain vX.Y.Z tags in release-please ([8cf0249](https://github.com/tmac1973/haruspex/commit/8cf0249f24e5fa3d3c58a259bf3cdcb31620dc01))
* move searchSteps and sourceUrls to per-conversation state ([035ed06](https://github.com/tmac1973/haruspex/commit/035ed06c44c7174aa23b06ab41494cb7aefc7ed1))
* remote status race, link handling, and agent-loop diagnostics ([08840b6](https://github.com/tmac1973/haruspex/commit/08840b66aa7011cb746975ee2ef4770c2250d337))
* remote status race, link handling, and agent-loop diagnostics ([bbdf5b9](https://github.com/tmac1973/haruspex/commit/bbdf5b9b04dbfca78733d58fac9a4db822b7d591))
* restore citation example and anchor text instruction in system prompt ([ef08d33](https://github.com/tmac1973/haruspex/commit/ef08d336e6371699dc68e3b77e3603f48ef5c748))
* restore mandatory citation instructions in system prompt ([246108e](https://github.com/tmac1973/haruspex/commit/246108ea634855c80bfc556537aa3c63563038b9))
* **ui:** make email provider dropdown readable ([550cb60](https://github.com/tmac1973/haruspex/commit/550cb6035d62d72eaaed10147cde81e78f14c52c))
* **ui:** prevent sidebar scrollbar from covering chat delete button ([89acea3](https://github.com/tmac1973/haruspex/commit/89acea3ab1a6087fbfcf8ae199e98bc3b5de07d5))

## [0.1.25](https://github.com/tmac1973/haruspex/compare/v0.1.24...v0.1.25) (2026-04-28)


### Features

* show app version in header and window title ([e53b0a6](https://github.com/tmac1973/haruspex/commit/e53b0a64ddd4fafb174d68dd28be0cdaa7b033df))

## [0.1.24](https://github.com/tmac1973/haruspex/compare/v0.1.23...v0.1.24) (2026-04-26)


### Bug Fixes

* remote status race, link handling, and agent-loop diagnostics ([08840b6](https://github.com/tmac1973/haruspex/commit/08840b66aa7011cb746975ee2ef4770c2250d337))
* remote status race, link handling, and agent-loop diagnostics ([bbdf5b9](https://github.com/tmac1973/haruspex/commit/bbdf5b9b04dbfca78733d58fac9a4db822b7d591))

## [0.1.23](https://github.com/tmac1973/haruspex/compare/v0.1.22...v0.1.23) (2026-04-23)


### Bug Fixes

* **build:** re-sign sidecars and dylibs after install_name_tool ([26a1572](https://github.com/tmac1973/haruspex/commit/26a157221f530b756942aef3a8bf12f1ac48db84))
* **build:** re-sign sidecars and dylibs after install_name_tool ([8ae6fea](https://github.com/tmac1973/haruspex/commit/8ae6feacc9ae7329906e188ca85a4aca70b438d3))

## [0.1.22](https://github.com/tmac1973/haruspex/compare/v0.1.21...v0.1.22) (2026-04-23)


### Bug Fixes

* **build:** bundle homebrew dylibs into macOS sidecars ([0ab090f](https://github.com/tmac1973/haruspex/commit/0ab090f95837c7a536c5fbcf7b4e85185739a2e4))

## [0.1.21](https://github.com/tmac1973/haruspex/compare/v0.1.20...v0.1.21) (2026-04-20)


### Features

* add HTTP/HTTPS proxy configuration ([4131287](https://github.com/tmac1973/haruspex/commit/413128754d9089cb9b3e424d37c769b93e502465))
* **chat:** clickable inline citations with paywall and quality guards ([209867b](https://github.com/tmac1973/haruspex/commit/209867b1c6791460e2bdb1164e980cf88d763a11))
* HTTP proxy config, copy buttons, plus citation and UI fixes ([ca44f6c](https://github.com/tmac1973/haruspex/commit/ca44f6c8db8ca386de7f230291bae304cbba8990))
* **ui:** add copy-to-clipboard buttons on messages and search details ([70d89cc](https://github.com/tmac1973/haruspex/commit/70d89cc6c00325889a9dc5ab08b746f4a0c48454))


### Bug Fixes

* **audio:** use device's native config for mic capture on Windows ([fac07bb](https://github.com/tmac1973/haruspex/commit/fac07bbed47c31e3bd5ed77bdd69e021068cfa4f))
* **build:** disable -march=native in sidecar builds ([fa45a9f](https://github.com/tmac1973/haruspex/commit/fa45a9f25604e20677efe3fb5e24f49874d713e5))
* **ci:** drop --offline and --workspace from Cargo.lock sync ([7d5df0b](https://github.com/tmac1973/haruspex/commit/7d5df0b7b7455d4bb951bbbaf4f2b160db0e2d42))
* **ci:** use plain vX.Y.Z tags in release-please ([8cf0249](https://github.com/tmac1973/haruspex/commit/8cf0249f24e5fa3d3c58a259bf3cdcb31620dc01))
* move searchSteps and sourceUrls to per-conversation state ([035ed06](https://github.com/tmac1973/haruspex/commit/035ed06c44c7174aa23b06ab41494cb7aefc7ed1))
* restore citation example and anchor text instruction in system prompt ([ef08d33](https://github.com/tmac1973/haruspex/commit/ef08d336e6371699dc68e3b77e3603f48ef5c748))
* restore mandatory citation instructions in system prompt ([246108e](https://github.com/tmac1973/haruspex/commit/246108ea634855c80bfc556537aa3c63563038b9))
* **ui:** make email provider dropdown readable ([550cb60](https://github.com/tmac1973/haruspex/commit/550cb6035d62d72eaaed10147cde81e78f14c52c))
* **ui:** prevent sidebar scrollbar from covering chat delete button ([89acea3](https://github.com/tmac1973/haruspex/commit/89acea3ab1a6087fbfcf8ae199e98bc3b5de07d5))

## [0.1.20](https://github.com/tmac1973/haruspex/compare/v0.1.19...v0.1.20) (2026-04-14)


### Bug Fixes

* **audio:** use device's native config for mic capture on Windows ([fac07bb](https://github.com/tmac1973/haruspex/commit/fac07bbed47c31e3bd5ed77bdd69e021068cfa4f))
* **build:** disable -march=native in sidecar builds ([fa45a9f](https://github.com/tmac1973/haruspex/commit/fa45a9f25604e20677efe3fb5e24f49874d713e5))
* **ci:** drop --offline and --workspace from Cargo.lock sync ([7d5df0b](https://github.com/tmac1973/haruspex/commit/7d5df0b7b7455d4bb951bbbaf4f2b160db0e2d42))
* **ci:** use plain vX.Y.Z tags in release-please ([8cf0249](https://github.com/tmac1973/haruspex/commit/8cf0249f24e5fa3d3c58a259bf3cdcb31620dc01))
* **ui:** prevent sidebar scrollbar from covering chat delete button ([89acea3](https://github.com/tmac1973/haruspex/commit/89acea3ab1a6087fbfcf8ae199e98bc3b5de07d5))

## [0.1.19](https://github.com/tmac1973/haruspex/compare/v0.1.18...v0.1.19) (2026-04-14)


### Bug Fixes

* **audio:** use device's native config for mic capture on Windows ([fac07bb](https://github.com/tmac1973/haruspex/commit/fac07bbed47c31e3bd5ed77bdd69e021068cfa4f))
* **ui:** prevent sidebar scrollbar from covering chat delete button ([89acea3](https://github.com/tmac1973/haruspex/commit/89acea3ab1a6087fbfcf8ae199e98bc3b5de07d5))

## [0.1.18](https://github.com/tmac1973/haruspex/compare/v0.1.17...v0.1.18) (2026-04-13)


### Bug Fixes

* **build:** disable -march=native in sidecar builds ([fa45a9f](https://github.com/tmac1973/haruspex/commit/fa45a9f25604e20677efe3fb5e24f49874d713e5))
* **ci:** drop --offline and --workspace from Cargo.lock sync ([7d5df0b](https://github.com/tmac1973/haruspex/commit/7d5df0b7b7455d4bb951bbbaf4f2b160db0e2d42))
* **ci:** use plain vX.Y.Z tags in release-please ([8cf0249](https://github.com/tmac1973/haruspex/commit/8cf0249f24e5fa3d3c58a259bf3cdcb31620dc01))
